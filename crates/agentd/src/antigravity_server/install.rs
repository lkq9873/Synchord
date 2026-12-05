//! The desktop's versioned installation layout, with reviewed pins, Hub-latest
//! upgrades, pre-activation 34-RPC self-checks, and one-click rollback.
use std::{
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use base64::Engine;
use ring::digest::{Context, SHA256};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
    sync::watch,
};

mod retention;

pub(crate) const VERSION: &str = "2.22.0";
const EXECUTION: &str = "5446056071266304";
const PREVIOUS_VERSION: &str = "2.19.1";
const LATEST_REVIEWED_VERSION: &str = "2.26.0";
const LATEST_REVIEWED_EXECUTION: &str = "6546645232517120";
pub(crate) const RELEASES: &str =
    "https://antigravity-hub-auto-updater-974169037036.us-central1.run.app/releases";
const MAX_BINARY: usize = 256 * 1024 * 1024;
const MAX_SOLID_BLOCK: u64 = 1024 * 1024 * 1024;

const NSIS_ALIGN: u64 = 512;
const NSIS_FIRSTHEADER_SIZE: u64 = 28;
const NSIS_MAX_STUB: u64 = 8 * 1024 * 1024;
const NSIS_SIGINFO: u32 = 0xDEAD_BEEF;
const NSIS_MAGIC: &[u8; 12] = b"NullsoftInst";
const NSIS_FLAG_NO_CRC: u32 = 0x4;
const NSIS_MAX_BLOCKS: usize = 10_000;
const SEVENZ_HEADER: &[u8; 8] = b"7z\xBC\xAF\x27\x1C\x00\x04";

const ACTIVE_VERSION_FILE: &str = ".active-version";
const ROLLBACK_VERSION_FILE: &str = ".rollback-version";
const VERIFIED_SHA256_FILE: &str = ".verified-sha256";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SourceKind {
    RawBinary {
        subpath: &'static str,
    },
    WindowsNsis {
        subpath: &'static str,
        installer_sha256: &'static str,
    },
}

impl SourceKind {
    fn subpath(self) -> &'static str {
        match self {
            Self::RawBinary { subpath } | Self::WindowsNsis { subpath, .. } => subpath,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Platform {
    source: SourceKind,
    binary_sha256: &'static str,
    previous_binary_sha256: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct KnownPin {
    version: &'static str,
    execution_id: &'static str,
    os: &'static str,
    arch: &'static str,
    installer_sha256: Option<&'static str>,
    binary_sha256: &'static str,
}

const KNOWN_PINS: &[KnownPin] = &[
    KnownPin {
        version: PREVIOUS_VERSION,
        execution_id: "6046815158665216",
        os: "linux",
        arch: "x86_64",
        installer_sha256: None,
        binary_sha256: "2dce14e864bf5cb7fea8bdce56741570ce8a0efad00e9527224f0950d26ce891",
    },
    KnownPin {
        version: PREVIOUS_VERSION,
        execution_id: "6046815158665216",
        os: "linux",
        arch: "aarch64",
        installer_sha256: None,
        binary_sha256: "6f738eba385f68d66c83dfd50546346a30688422d364fa398d2f9155586853da",
    },
    KnownPin {
        version: VERSION,
        execution_id: EXECUTION,
        os: "linux",
        arch: "x86_64",
        installer_sha256: None,
        binary_sha256: "bbb745ed391e82bb18ed85ceef36bb646a2a0cf801903bc1ef0b8e6df8ba1bc8",
    },
    KnownPin {
        version: VERSION,
        execution_id: EXECUTION,
        os: "linux",
        arch: "aarch64",
        installer_sha256: None,
        binary_sha256: "195e720d36c725925bacebc31463df2e2f23a3efd6337072d69e9c6b5882c702",
    },
    KnownPin {
        version: VERSION,
        execution_id: EXECUTION,
        os: "windows",
        arch: "x86_64",
        installer_sha256: Some("970c8180dde41ccb67b944eda9755a35d5ce669f6db5b501399dc069d73f667d"),
        binary_sha256: "11ae03b090e9fb548f99d8547aeab030d2a8dba9cc03aff897e23f6a1977956b",
    },
    KnownPin {
        version: LATEST_REVIEWED_VERSION,
        execution_id: LATEST_REVIEWED_EXECUTION,
        os: "linux",
        arch: "x86_64",
        installer_sha256: None,
        binary_sha256: "4711bd2c175ee9868e67f30c3dbf5dcef36866a6c89d4f6feb14eac7a46dd6d8",
    },
    KnownPin {
        version: LATEST_REVIEWED_VERSION,
        execution_id: LATEST_REVIEWED_EXECUTION,
        os: "linux",
        arch: "aarch64",
        installer_sha256: None,
        binary_sha256: "1563e18584b843307a67633154ec3d14990190141e81fe6a9f86f2377a74eb21",
    },
    KnownPin {
        version: LATEST_REVIEWED_VERSION,
        execution_id: LATEST_REVIEWED_EXECUTION,
        os: "windows",
        arch: "x86_64",
        installer_sha256: Some("2444dfef9ff280b3c418399ff259c66684c98886bece26290484cf80c33756c9"),
        binary_sha256: "4575b7fa20280b87b527e5d6075648126b8a11e39d78fe70c4d29df2c1466ca5",
    },
];

pub(crate) fn parse_version(value: &str) -> Option<[u64; 3]> {
    if value.len() > 32 {
        return None;
    }
    let mut parts = value.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !value.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return None;
    }
    Some([major, minor, patch])
}

/// Extract a semver directory component directly above the executable (for
/// example `~/.antigravity-server/bin/2.34.0/language_server` -> `"2.34.0"`).
/// Used only as the `--override_ide_version` hint when starting an unverified
/// override binary so server-side Mendel gates see the binary's own version;
/// never used to label an unverified binary as reviewed.
pub(crate) fn directory_version(path: &Path) -> Option<String> {
    path.parent()
        .and_then(|parent| parent.file_name())
        .and_then(|name| name.to_str())
        .filter(|name| parse_version(name).is_some())
        .map(str::to_owned)
}

fn valid_execution_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 32 && value.bytes().all(|b| b.is_ascii_digit())
}

fn known_pin_for(os: &str, arch: &str, version: &str) -> Option<&'static KnownPin> {
    KNOWN_PINS
        .iter()
        .find(|p| p.os == os && p.arch == arch && p.version == version)
}

fn known_execution_for(version: &str) -> Option<&'static str> {
    KNOWN_PINS
        .iter()
        .find(|p| p.version == version)
        .map(|p| p.execution_id)
}

fn read_version_marker(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() > 64 {
        return None;
    }
    let text = std::str::from_utf8(&bytes).ok()?.trim();
    parse_version(text).map(|_| text.to_owned())
}

fn read_sha256_marker(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() > 128 {
        return None;
    }
    let text = std::str::from_utf8(&bytes).ok()?.trim();
    (text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| text.to_ascii_lowercase())
}

pub(crate) fn home_from(
    windows: bool,
    home: Option<std::ffi::OsString>,
    userprofile: Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    let candidates = if windows {
        [userprofile, home]
    } else {
        [home, userprofile]
    };
    candidates
        .into_iter()
        .flatten()
        .map(PathBuf::from)
        .find(|p| {
            if windows == cfg!(windows) {
                p.is_absolute()
            } else if windows {
                p.to_str().is_some_and(super::policy::is_windows_drive)
            } else {
                p.to_str().is_some_and(|s| s.starts_with('/'))
            }
        })
}

pub(crate) fn home_dir() -> Option<PathBuf> {
    home_from(
        cfg!(windows),
        std::env::var_os("HOME"),
        std::env::var_os("USERPROFILE"),
    )
}

pub(crate) fn home() -> Result<PathBuf, String> {
    home_dir().ok_or_else(|| "Antigravity needs an absolute Agent home directory".into())
}

fn binary_name(windows: bool) -> &'static str {
    if windows {
        "language_server.exe"
    } else {
        "language_server"
    }
}

pub(crate) fn entry_at_version_for(windows: bool, home: &Path, version: &str) -> PathBuf {
    home.join(".antigravity-server/bin")
        .join(version)
        .join(binary_name(windows))
}

pub(crate) fn entry_at_version(home: &Path, version: &str) -> PathBuf {
    entry_at_version_for(cfg!(windows), home, version)
}

fn entry_at_for(windows: bool, home: &Path) -> PathBuf {
    let root = home.join(".antigravity-server/bin");
    let name = binary_name(windows);
    if let Some(active) = read_version_marker(&root.join(ACTIVE_VERSION_FILE)) {
        let candidate = root.join(&active).join(name);
        if candidate.symlink_metadata().is_ok() {
            return candidate;
        }
    }
    root.join(VERSION).join(name)
}

pub(crate) fn entry_at(home: &Path) -> PathBuf {
    entry_at_for(cfg!(windows), home)
}

pub(crate) fn entry() -> Result<PathBuf, String> {
    Ok(entry_at(&home()?))
}

pub(crate) fn selected() -> Result<PathBuf, String> {
    match std::env::var_os("SYNCHORD_ANTIGRAVITY_SERVER_PATH") {
        Some(path) => crate::agent_registry::resolve_executable(&path)
            .ok_or_else(|| "The configured Antigravity server is unavailable".into()),
        None => Ok(candidate_at(&home()?)),
    }
}

/// Keep the last reviewed installation usable until maintenance installs the
/// new version beside it. A present but invalid new binary must not be concealed.
fn candidate_at(home: &Path) -> PathBuf {
    candidate_at_for(cfg!(windows), home)
}

fn candidate_at_for(windows: bool, home: &Path) -> PathBuf {
    candidate_in_for(windows, &home.join(".antigravity-server/bin"))
}

fn candidate_in_for(windows: bool, root: &Path) -> PathBuf {
    let name = binary_name(windows);
    if let Some(active) = read_version_marker(&root.join(ACTIVE_VERSION_FILE)) {
        let candidate = root.join(&active).join(name);
        if candidate.symlink_metadata().is_ok() {
            return candidate;
        }
    }
    let current = root.join(VERSION).join(name);
    let previous = root.join(PREVIOUS_VERSION).join(name);
    if current.symlink_metadata().is_err() && previous.is_file() {
        previous
    } else {
        current
    }
}

pub(crate) fn rollback_version_at_for(windows: bool, home: &Path) -> Option<String> {
    let root = home.join(".antigravity-server/bin");
    let name = binary_name(windows);
    let current_path = candidate_in_for(windows, &root);
    if !current_path.is_file() {
        return None;
    }
    let current_ver = current_path.parent()?.file_name()?.to_str()?;
    if let Some(rb) = read_version_marker(&root.join(ROLLBACK_VERSION_FILE))
        && rb != current_ver
        && root.join(&rb).join(name).is_file()
    {
        return Some(rb);
    }
    if current_ver != VERSION && root.join(VERSION).join(name).is_file() {
        return Some(VERSION.to_owned());
    }
    if current_ver == VERSION && root.join(PREVIOUS_VERSION).join(name).is_file() {
        return Some(PREVIOUS_VERSION.to_owned());
    }
    None
}

pub(crate) fn rollback_version_at(home: &Path) -> Option<String> {
    rollback_version_at_for(cfg!(windows), home)
}

fn platform_for(os: &str, arch: &str) -> Result<Platform, String> {
    match (os, arch) {
        ("linux", "x86_64") => Ok(Platform {
            source: SourceKind::RawBinary {
                subpath: "unsigned/language_server-linux-x64",
            },
            binary_sha256: "bbb745ed391e82bb18ed85ceef36bb646a2a0cf801903bc1ef0b8e6df8ba1bc8",
            previous_binary_sha256: Some(
                "2dce14e864bf5cb7fea8bdce56741570ce8a0efad00e9527224f0950d26ce891",
            ),
        }),
        ("linux", "aarch64") => Ok(Platform {
            source: SourceKind::RawBinary {
                subpath: "unsigned/language_server-linux-arm64",
            },
            binary_sha256: "195e720d36c725925bacebc31463df2e2f23a3efd6337072d69e9c6b5882c702",
            previous_binary_sha256: Some(
                "6f738eba385f68d66c83dfd50546346a30688422d364fa398d2f9155586853da",
            ),
        }),
        ("windows", "x86_64") => Ok(Platform {
            source: SourceKind::WindowsNsis {
                subpath: "windows-x64/Antigravity-x64.exe",
                installer_sha256: "970c8180dde41ccb67b944eda9755a35d5ce669f6db5b501399dc069d73f667d",
            },
            binary_sha256: "11ae03b090e9fb548f99d8547aeab030d2a8dba9cc03aff897e23f6a1977956b",
            previous_binary_sha256: None,
        }),
        _ => Err(
            "Antigravity server installation is supported on Linux x64/arm64 and Windows x64"
                .into(),
        ),
    }
}

fn platform() -> Result<Platform, String> {
    platform_for(std::env::consts::OS, std::env::consts::ARCH)
}

#[cfg(test)]
pub(crate) fn pinned_report(releases: &Value) -> Result<Value, String> {
    let rows = releases
        .as_array()
        .filter(|r| r.len() <= 1000)
        .ok_or("Invalid Antigravity server release list")?;
    let row = rows
        .iter()
        .find(|r| r["version"].as_str() == Some(VERSION))
        .ok_or("The verified Antigravity server version is no longer published")?;
    if row["execution_id"].as_str() != Some(EXECUTION) {
        return Err("The verified Antigravity server release identity changed".into());
    }
    platform()?;
    Ok(json!({"version":VERSION,"execution_id":EXECUTION}))
}

pub(crate) fn latest_report(releases: &Value) -> Result<Value, String> {
    let rows = releases
        .as_array()
        .filter(|r| !r.is_empty() && r.len() <= 1000)
        .ok_or("Invalid Antigravity server release list")?;
    let mut best: Option<([u64; 3], &str, &str)> = None;
    for row in rows {
        let Some(ver) = row["version"].as_str() else {
            continue;
        };
        let Some(exec) = row["execution_id"].as_str() else {
            continue;
        };
        let Some(parsed) = parse_version(ver) else {
            continue;
        };
        if !valid_execution_id(exec) {
            continue;
        }
        if let Some(expected_exec) = known_execution_for(ver)
            && exec != expected_exec
        {
            return Err("The verified Antigravity server release identity changed".into());
        }
        if best.is_none_or(|(best_ver, _, _)| parsed > best_ver) {
            best = Some((parsed, ver, exec));
        }
    }
    let (_, version, execution_id) =
        best.ok_or("No valid Antigravity server release in published list")?;
    platform()?;
    Ok(json!({"version":version,"execution_id":execution_id}))
}

pub(crate) fn verify(path: &Path) -> Result<(), String> {
    let digest = checksum(path)?;
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    let spec = platform_for(os, arch)?;
    if let Some(dir_ver) = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .filter(|s| parse_version(s).is_some())
    {
        if let Some(pin) = known_pin_for(os, arch, dir_ver) {
            if digest != pin.binary_sha256 {
                return Err(
                    "Antigravity server checksum does not match the verified version".into(),
                );
            }
            return Ok(());
        }
        if let Some(parent) = path.parent()
            && read_sha256_marker(&parent.join(VERIFIED_SHA256_FILE)).as_deref()
                == Some(digest.as_str())
        {
            return Ok(());
        }
        return Err("Antigravity server checksum does not match the verified version".into());
    }
    if digest != spec.binary_sha256 {
        return Err("Antigravity server checksum does not match the verified version".into());
    }
    Ok(())
}

fn checksum(path: &Path) -> Result<String, String> {
    let mut file = std::fs::File::open(path).map_err(|_| "Antigravity server is not installed")?;
    let metadata = file
        .metadata()
        .map_err(|_| "Cannot inspect Antigravity server")?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > MAX_BINARY as u64 {
        return Err("Invalid Antigravity server size".into());
    }
    let mut digest = Context::new(&SHA256);
    let mut buffer = [0; 64 * 1024];
    loop {
        let n = file
            .read(&mut buffer)
            .map_err(|_| "Cannot verify Antigravity server")?;
        if n == 0 {
            break;
        }
        digest.update(&buffer[..n]);
    }
    Ok(digest
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

pub(crate) const MISSING: &str = "Antigravity's desktop server component is not installed";

/// A version comes from reviewed bytes, including custom overrides. Unknown
/// executables may be used explicitly but are not labelled with our pin.
pub(crate) async fn known_version(path: PathBuf) -> Result<Option<String>, String> {
    tokio::task::spawn_blocking(move || {
        let digest = checksum(&path)?;
        if let Some(v) = version_for_checksum(&digest)? {
            return Ok(Some(v.to_owned()));
        }
        if let Some(parent) = path.parent()
            && let Some(dir_ver) = parent.file_name().and_then(|s| s.to_str())
            && parse_version(dir_ver).is_some()
            && known_execution_for(dir_ver).is_none()
            && read_sha256_marker(&parent.join(VERIFIED_SHA256_FILE)).as_deref()
                == Some(digest.as_str())
        {
            return Ok(Some(dir_ver.to_owned()));
        }
        Ok(None)
    })
    .await
    .map_err(|_| "Cannot inspect Antigravity server version")?
}

fn version_for_checksum_on(spec: Platform, digest: &str) -> Option<&'static str> {
    if digest == spec.binary_sha256 {
        return Some(VERSION);
    }
    if spec.previous_binary_sha256 == Some(digest) {
        return Some(PREVIOUS_VERSION);
    }
    KNOWN_PINS
        .iter()
        .find(|p| p.binary_sha256 == digest && p.source_matches(spec))
        .map(|p| p.version)
}

impl KnownPin {
    fn source_matches(&self, spec: Platform) -> bool {
        match (self.os, self.arch, spec.source) {
            ("linux", "x86_64", SourceKind::RawBinary { subpath }) => {
                subpath == "unsigned/language_server-linux-x64"
            }
            ("linux", "aarch64", SourceKind::RawBinary { subpath }) => {
                subpath == "unsigned/language_server-linux-arm64"
            }
            ("windows", "x86_64", SourceKind::WindowsNsis { subpath, .. }) => {
                subpath == "windows-x64/Antigravity-x64.exe"
            }
            _ => false,
        }
    }
}

fn version_for_checksum(digest: &str) -> Result<Option<&'static str>, String> {
    Ok(version_for_checksum_on(platform()?, digest))
}

/// The verified active or preceding pin, or why there is none. Never download:
/// a health check, a sign-in or a new conversation must not fetch 180 MB
/// behind the user's back. Maintenance (`agent.update`) installs it.
pub(crate) async fn installed_at(home: &Path) -> Result<(PathBuf, String), String> {
    let path = candidate_at(home);
    if !path.is_file() {
        if path.symlink_metadata().is_ok() {
            return Err("Invalid Antigravity server installation".into());
        }
        return Err(MISSING.into());
    }
    let version = known_version(path.clone())
        .await?
        .ok_or("Antigravity server checksum does not match a reviewed version")?;
    let expected = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .unwrap_or(VERSION);
    if version != expected {
        return Err("Antigravity server version does not match its installation directory".into());
    }
    Ok((path, version))
}

/// `verify` reads the whole binary; keep that off the async workers.
pub(crate) async fn verified(path: PathBuf) -> Result<(), String> {
    tokio::task::spawn_blocking(move || verify(&path))
        .await
        .map_err(|_| "Cannot verify Antigravity server")?
}

pub(crate) async fn download_version(
    home: &Path,
    report: &Value,
    on_verifying: impl FnOnce(),
    cancel: &mut watch::Receiver<bool>,
) -> Result<PathBuf, String> {
    let mut work_cancel = cancel.clone();
    let work = async {
        let version = report["version"]
            .as_str()
            .filter(|v| parse_version(v).is_some())
            .ok_or("Invalid target Antigravity server version")?;
        let execution_id = report["execution_id"]
            .as_str()
            .filter(|e| valid_execution_id(e))
            .ok_or("Invalid target Antigravity server release execution id")?;
        let os = std::env::consts::OS;
        let arch = std::env::consts::ARCH;
        let spec = platform_for(os, arch)?;
        let pin = known_pin_for(os, arch, version);
        if let Some(expected_exec) = known_execution_for(version)
            && execution_id != expected_exec
        {
            return Err("The verified Antigravity server release identity changed".into());
        }

        let bin_root = home.join(".antigravity-server/bin");
        tokio::fs::create_dir_all(&bin_root)
            .await
            .map_err(|_| "Cannot create Antigravity server root directory")?;
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(bin_root.join(".install.lock"))
            .map_err(|_| "Cannot lock Antigravity installation")?;
        fs2::FileExt::try_lock_exclusive(&lock)
            .map_err(|_| "Antigravity server installation is busy")?;

        let previous_active = installed_at(home).await.ok().map(|(_, v)| v);
        let dest = entry_at_version(home, version);
        let parent = dest.parent().unwrap().to_path_buf();
        let created_parent = !parent.exists();
        tokio::fs::create_dir_all(&parent)
            .await
            .map_err(|_| "Cannot create Antigravity server directory")?;

        if dest.exists() && verified(dest.clone()).await.is_ok() {
            on_verifying();
            self_check(&dest, version, &mut work_cancel).await?;
            super::process::stop_for_maintenance().await;
            record_active_and_rollback(&bin_root, version, previous_active.as_deref())?;
            retention::after_activation(home, lock).await;
            return Ok(dest);
        }

        // No limit on the whole download: 180 MB takes a slow connection
        // many minutes. One that stops answering is given up on instead.
        let http = reqwest::Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(30))
            .read_timeout(Duration::from_secs(60))
            .build()
            .map_err(|_| "Cannot create the Antigravity installer")?;
        let releases = read_small(
            http.get(RELEASES)
                .send()
                .await
                .map_err(|_| "Cannot read Antigravity releases")?,
        )
        .await?;
        let row = releases
            .as_array()
            .and_then(|rows| rows.iter().find(|r| r["version"].as_str() == Some(version)))
            .ok_or("The target Antigravity server version is no longer published")?;
        if row["execution_id"].as_str() != Some(execution_id) {
            return Err("The target Antigravity server release identity changed".into());
        }

        let url = format!(
            "https://storage.googleapis.com/antigravity-public/antigravity-hub/{version}-{execution_id}/{}",
            spec.source.subpath()
        );
        let stage = Stage(parent.join(format!(".download-{}", uuid::Uuid::new_v4())));
        let download_res: Result<String, String> = async {
            match spec.source {
                SourceKind::RawBinary { .. } => {
                    download_to_stage(&http, &url, &stage.0).await?;
                }
                SourceKind::WindowsNsis { .. } => {
                    let installer =
                        Stage(parent.join(format!(".installer-{}", uuid::Uuid::new_v4())));
                    download_to_stage(&http, &url, &installer.0).await?;
                    if let Some(expected_installer_sha) = pin.and_then(|p| p.installer_sha256) {
                        let installer_path = installer.0.clone();
                        tokio::task::spawn_blocking(move || {
                            if checksum(&installer_path)? != expected_installer_sha {
                                return Err(
                                    "Antigravity installer checksum does not match the verified version"
                                        .into(),
                                );
                            }
                            Ok::<(), String>(())
                        })
                        .await
                        .map_err(|_| "Cannot verify Antigravity installer")??;
                    }
                    let installer_path = installer.0.clone();
                    let extracted_path = stage.0.clone();
                    tokio::task::spawn_blocking(move || {
                        extract_windows_server(&installer_path, &extracted_path)
                    })
                    .await
                    .map_err(|_| "Cannot unpack Antigravity Windows installer")??;
                    drop(installer);
                }
            }
            let staged_path = stage.0.clone();
            let expected_sha = pin.map(|p| p.binary_sha256);
            tokio::task::spawn_blocking(move || {
                validate_executable_header(&staged_path, os, arch)?;
                let digest = checksum(&staged_path)?;
                if let Some(expected) = expected_sha
                    && digest != expected
                {
                    return Err(
                        "Antigravity server checksum does not match the verified version".into(),
                    );
                }
                Ok::<String, String>(digest)
            })
            .await
            .map_err(|_| "Cannot verify Antigravity server")?
        }
        .await;

        let digest = match download_res {
            Ok(d) => d,
            Err(err) => {
                drop(stage);
                if created_parent {
                    let _ = std::fs::remove_dir(&parent);
                }
                return Err(err);
            }
        };

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&stage.0, std::fs::Permissions::from_mode(0o700));
        }

        on_verifying();
        if let Err(err) = self_check(&stage.0, version, &mut work_cancel).await {
            drop(stage);
            if created_parent {
                let _ = std::fs::remove_dir(&parent);
            }
            return Err(format!("VERIFICATION_FAILED: {err}"));
        }

        super::process::stop_for_maintenance().await;
        write_atomic_text(&parent.join(VERIFIED_SHA256_FILE), &format!("{digest}\n"))?;
        activate_staged(&stage.0, &dest, &parent)?;
        record_active_and_rollback(&bin_root, version, previous_active.as_deref())?;
        retention::after_activation(home, lock).await;
        Ok(dest)
    };
    tokio::select! { result = work => result, _ = cancel.changed() => Err("Antigravity server installation was interrupted".into()) }
}

pub(crate) async fn rollback(
    home: &Path,
    cancel: &mut watch::Receiver<bool>,
) -> Result<(PathBuf, String), String> {
    let work = async {
        let bin_root = home.join(".antigravity-server/bin");
        tokio::fs::create_dir_all(&bin_root)
            .await
            .map_err(|_| "Cannot access Antigravity server directory")?;
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(bin_root.join(".install.lock"))
            .map_err(|_| "Cannot lock Antigravity installation")?;
        fs2::FileExt::try_lock_exclusive(&lock)
            .map_err(|_| "Antigravity server installation is busy")?;

        let (_, previous_active) = installed_at(home).await?;
        let target_version = match rollback_version_at(home) {
            Some(v) => v,
            None => {
                let (_, active_ver) = installed_at(home).await?;
                active_ver
            }
        };
        let target_path = entry_at_version(home, &target_version);
        if !target_path.is_file() {
            return Err("Rollback Antigravity server version is not installed".into());
        }
        verified(target_path.clone()).await?;
        super::process::stop_for_maintenance().await;
        record_active_and_rollback(&bin_root, &target_version, Some(&previous_active))?;
        retention::after_activation(home, lock).await;
        Ok((target_path, target_version))
    };
    tokio::select! { result = work => result, _ = cancel.changed() => Err("Antigravity server rollback was interrupted".into()) }
}

fn record_active_and_rollback(
    bin_root: &Path,
    new_version: &str,
    previous_active: Option<&str>,
) -> Result<(), String> {
    if let Some(prev) = previous_active
        && prev != new_version
    {
        write_atomic_text(&bin_root.join(ROLLBACK_VERSION_FILE), &format!("{prev}\n"))?;
    }
    write_atomic_text(
        &bin_root.join(ACTIVE_VERSION_FILE),
        &format!("{new_version}\n"),
    )?;
    sync_parent_dir(bin_root)
}

fn write_atomic_text(path: &Path, contents: &str) -> Result<(), String> {
    crate::atomic_file::write(path, contents.as_bytes())
        .map_err(|_| "Cannot write Antigravity metadata file".into())
}

const CRC32C_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut crc = i as u32;
        let mut bit = 0;
        while bit < 8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0x82F6_3B78;
            } else {
                crc >>= 1;
            }
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
};

fn crc32c_update(mut state: u32, bytes: &[u8]) -> u32 {
    for &b in bytes {
        let idx = ((state ^ (b as u32)) & 0xFF) as usize;
        state = (state >> 8) ^ CRC32C_TABLE[idx];
    }
    state
}

fn parse_gcs_crc32c(headers: &reqwest::header::HeaderMap) -> Option<u32> {
    for value in headers.get_all("x-goog-hash") {
        let Ok(text) = value.to_str() else {
            continue;
        };
        for item in text.split(',') {
            if let Some(b64) = item.trim().strip_prefix("crc32c=")
                && let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(b64.trim())
                && let Ok(bytes) = <[u8; 4]>::try_from(decoded.as_slice())
            {
                return Some(u32::from_be_bytes(bytes));
            }
        }
    }
    None
}

fn validate_executable_header(path: &Path, os: &str, arch: &str) -> Result<(), String> {
    let mut file =
        std::fs::File::open(path).map_err(|_| "Cannot open staged Antigravity binary")?;
    let mut hdr = [0u8; 64];
    file.read_exact(&mut hdr)
        .map_err(|_| "Staged Antigravity binary is truncated")?;
    match (os, arch) {
        ("linux", "x86_64" | "aarch64") => {
            let expected_machine: u16 = if arch == "aarch64" { 183 } else { 62 };
            let machine = u16::from_le_bytes([hdr[18], hdr[19]]);
            if &hdr[0..4] != b"\x7FELF" || hdr[4] != 2 || hdr[5] != 1 || machine != expected_machine
            {
                return Err(
                    "Staged Antigravity binary is not a valid Linux ELF64 executable".into(),
                );
            }
            Ok(())
        }
        ("windows", "x86_64") => {
            if &hdr[0..2] != b"MZ" {
                return Err(
                    "Staged Antigravity binary is not a valid Windows PE executable".into(),
                );
            }
            let pe_offset = u32::from_le_bytes(hdr[60..64].try_into().unwrap()) as u64;
            let mut pe = [0u8; 6];
            file.seek(SeekFrom::Start(pe_offset))
                .and_then(|_| file.read_exact(&mut pe))
                .map_err(|_| "Cannot read Windows PE header of staged Antigravity binary")?;
            let machine = u16::from_le_bytes([pe[4], pe[5]]);
            if &pe[0..4] != b"PE\0\0" || machine != 0x8664 {
                return Err(
                    "Staged Antigravity binary is not a valid Windows x64 executable".into(),
                );
            }
            Ok(())
        }
        _ => Err("Unsupported platform for Antigravity executable verification".into()),
    }
}

async fn download_to_stage(http: &reqwest::Client, url: &str, stage: &Path) -> Result<(), String> {
    let mut response = http
        .get(url)
        .send()
        .await
        .map_err(|_| "Cannot download Antigravity server")?
        .error_for_status()
        .map_err(|_| "Antigravity server download was refused")?;
    let expected_len = response.content_length();
    if expected_len.is_some_and(|n| n == 0 || n > MAX_BINARY as u64) {
        return Err("Antigravity server download is too large".into());
    }
    let expected_crc32c = parse_gcs_crc32c(response.headers());
    let mut file = tokio::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(stage)
        .await
        .map_err(|_| "Cannot stage Antigravity server")?;
    let mut total = 0usize;
    let mut crc_state = 0xFFFF_FFFFu32;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Antigravity download was interrupted")?
    {
        total += chunk.len();
        if total > MAX_BINARY {
            return Err("Antigravity server download is too large".into());
        }
        crc_state = crc32c_update(crc_state, &chunk);
        file.write_all(&chunk)
            .await
            .map_err(|_| "Cannot write Antigravity server")?;
    }
    if let Some(len) = expected_len
        && total as u64 != len
    {
        return Err("Antigravity server download was truncated".into());
    }
    if let Some(expected_crc) = expected_crc32c
        && (crc_state ^ 0xFFFF_FFFF) != expected_crc
    {
        return Err("Antigravity server download failed GCS CRC32C verification".into());
    }
    file.sync_all()
        .await
        .map_err(|_| "Cannot flush Antigravity server".to_string())
}

struct SelfCheckDir(PathBuf);
impl Drop for SelfCheckDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn spawn_port_drain<R: tokio::io::AsyncRead + Unpin + Send + 'static>(
    pipe: R,
    tx: tokio::sync::mpsc::UnboundedSender<u16>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut lines = BufReader::new(pipe).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(port) = super::process::port_from_line(&line) {
                let _ = tx.send(port);
            }
        }
    })
}

/// Pre-activation self-check: starts `binary` in an isolated temporary home and
/// verifies that all RPC methods used by Synchord are registered and respond
/// properly without making any model calls.
pub(crate) async fn self_check(
    binary: &Path,
    target_version: &str,
    cancel: &mut watch::Receiver<bool>,
) -> Result<(), String> {
    let ide_version = if parse_version(target_version).is_some() {
        target_version
    } else {
        VERSION
    };
    let temp = SelfCheckDir(
        std::env::temp_dir().join(format!("synchord-agy-selfcheck-{}", uuid::Uuid::new_v4())),
    );
    let home = temp.0.join("home");
    let workspace = temp.0.join("workspace");
    std::fs::create_dir_all(&home)
        .and_then(|_| std::fs::create_dir_all(&workspace))
        .map_err(|_| "Cannot prepare Antigravity self-check directories".to_string())?;
    let csrf = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let mut command = Command::new(binary);
    command
        .current_dir(&home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("LOCALAPPDATA", home.join("AppData/Local"))
        .env("APPDATA", home.join("AppData/Roaming"))
        .env("ANTIGRAVITY_VSCODE_HOST", "1")
        .args([
            "--standalone",
            "--override_ide_name",
            "antigravity",
            "--subclient_type",
            "hub",
            "--override_ide_version",
            ide_version,
            "--override_user_agent_name",
            "antigravity",
            "--http_server_port",
            "0",
            "--csrf_token",
            &csrf,
            "--app_data_dir",
            super::process::APP_DATA_DIR,
            "--api_server_url",
            "https://generativelanguage.googleapis.com",
            "--cloud_code_endpoint",
            "https://daily-cloudcode-pa.googleapis.com",
            "--disable_telemetry",
            "--exit_on_stdin_close",
        ]);
    let mut child = crate::process_tree::ProcessTree::spawn(&mut command)
        .map_err(|_| "Cannot start staged Antigravity server for self-check".to_string())?;
    let stdin = child
        .stdin()
        .ok_or("Missing Antigravity self-check stdin")?;
    let stdout = child
        .stdout()
        .ok_or("Missing Antigravity self-check stdout")?;
    let stderr = child
        .stderr()
        .ok_or("Missing Antigravity self-check stderr")?;

    let (port_tx, mut port_rx) = tokio::sync::mpsc::unbounded_channel::<u16>();
    let out_task = spawn_port_drain(stdout, port_tx.clone());
    let err_task = spawn_port_drain(stderr, port_tx);

    let check_work = async {
        let port = tokio::time::timeout(Duration::from_secs(15), port_rx.recv())
            .await
            .map_err(|_| "Timed out waiting for Antigravity self-check HTTP port".to_string())?
            .ok_or_else(|| "Antigravity server exited before reporting HTTP port".to_string())?;
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|_| "Cannot create Antigravity self-check HTTP client".to_string())?;
        verify_rpc_surface(&http, port, &csrf, &workspace).await
    };

    let outcome = tokio::select! {
        res = check_work => res,
        _ = cancel.changed() => Err("Antigravity self-check was interrupted".into()),
    };

    drop(stdin);
    if tokio::time::timeout(Duration::from_secs(2), child.wait())
        .await
        .is_err()
    {
        child.start_kill();
        let _ = child.wait().await;
    }
    out_task.abort();
    err_task.abort();
    outcome
}

const REGISTERED_ONLY_RPCS: &[&str] = &[
    "Login",
    "RetrieveUserQuotaSummary",
    "GetSlashCommands",
    "GetTurnDiff",
    "SendUserCascadeMessage",
    "CancelCascadeInvocation",
    "CancelCascadeSteps",
    "HandleCascadeUserInteraction",
    "ForkConversation",
    "GetRevertPreview",
    "RevertToCascadeStep",
    "ToggleMcpServer",
    "JetboxWriteState",
    "DeletePlugin",
    "CheckDevToolsActivePort",
    "UpdateCustomization",
    "UpdateConversationAnnotations",
    "GetServerConfiguration",
];

async fn verify_rpc_surface(
    http: &reqwest::Client,
    port: u16,
    csrf: &str,
    workspace: &Path,
) -> Result<(), String> {
    let base = format!("http://127.0.0.1:{port}/exa.language_server_pb.LanguageServerService");
    let call_ok = |method: &'static str, body: Value| {
        let url = format!("{base}/{method}");
        async move {
            let response = http
                .post(&url)
                .header("Content-Type", "application/json")
                .header("Connect-Protocol-Version", "1")
                .header("x-codeium-csrf-token", csrf)
                .body(body.to_string())
                .send()
                .await
                .map_err(|_| format!("Self-check RPC {method} failed to connect"))?;
            if !response.status().is_success() {
                return Err(format!(
                    "Self-check RPC {method} returned HTTP {}",
                    response.status().as_u16()
                ));
            }
            let bytes = response
                .bytes()
                .await
                .map_err(|_| format!("Self-check RPC {method} response interrupted"))?;
            serde_json::from_slice::<Value>(&bytes)
                .map_err(|_| format!("Self-check RPC {method} returned invalid JSON"))
        }
    };

    let mut ready = false;
    for _ in 0..40 {
        if call_ok("Heartbeat", json!({})).await.is_ok() {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    if !ready {
        return Err("Self-check Heartbeat did not become ready".into());
    }

    let ws_uri = super::policy::file_uri(&workspace.to_string_lossy())?;
    let proj_id = uuid::Uuid::new_v4().to_string();
    let casc_id = uuid::Uuid::new_v4().to_string();
    let project = json!({
        "id": proj_id,
        "name": format!("Synchord conversation {proj_id}"),
        "isWorkspaceOnly": false,
        "projectResources": {"resources": [{"folderUri": ws_uri}]},
    });

    // 1..=13: Unary status, catalog, token-base, project, and cascade creation RPCs.
    call_ok("GetAuthStatus", json!({})).await?;
    let user_status = call_ok("GetUserStatus", json!({})).await?;
    if !user_status["userStatus"].is_object() {
        return Err("Self-check GetUserStatus missing userStatus object".into());
    }
    call_ok("GetAllSkills", json!({})).await?;
    call_ok("GetAllPlugins", json!({})).await?;
    call_ok("GetMcpServerStates", json!({})).await?;
    call_ok("GetCustomizationStates", json!({})).await?;
    call_ok("RefreshMcpServers", json!({})).await?;
    let token_base = call_ok("GetTokenBase", json!({"workspaceUris": [ws_uri]})).await?;
    if token_base.get("tokenBase").is_none() && token_base.get("customizationBudget").is_none() {
        return Err("Self-check GetTokenBase missing tokenBase and customizationBudget".into());
    }
    call_ok("CreateProject", json!({"project": project})).await?;
    let read_proj = call_ok("ReadProject", json!({"id": proj_id})).await?;
    if read_proj["project"]["id"].as_str() != Some(proj_id.as_str()) {
        return Err("Self-check ReadProject returned mismatched project id".into());
    }
    call_ok("UpdateProject", json!({"project": project})).await?;
    call_ok(
        "StartCascade",
        json!({
            "cascadeId": casc_id,
            "projectEnvConfig": {"projectId": proj_id, "defaultProjectEnvironment": {}},
            "source": "CORTEX_TRAJECTORY_SOURCE_CASCADE_CLIENT"
        }),
    )
    .await?;

    // 14: Connect server-streaming RPC `StreamAgentStateUpdates`.
    let stream_payload = serde_json::to_vec(&json!({
        "conversationId": casc_id,
        "subscriberId": "synchord-self-check",
        "trajectoryVerbosity": "CLIENT_TRAJECTORY_VERBOSITY_PROD_UI"
    }))
    .map_err(|_| "Cannot encode StreamAgentStateUpdates self-check frame".to_string())?;
    let mut envelope = Vec::with_capacity(5 + stream_payload.len());
    envelope.push(0u8);
    envelope.extend_from_slice(&(stream_payload.len() as u32).to_be_bytes());
    envelope.extend_from_slice(&stream_payload);
    let mut stream_resp = http
        .post(format!("{base}/StreamAgentStateUpdates"))
        .header("Content-Type", "application/connect+json")
        .header("Connect-Protocol-Version", "1")
        .header("x-codeium-csrf-token", csrf)
        .body(envelope)
        .send()
        .await
        .map_err(|_| "Self-check StreamAgentStateUpdates failed to connect".to_string())?;
    if !stream_resp.status().is_success() {
        return Err(format!(
            "Self-check StreamAgentStateUpdates returned HTTP {}",
            stream_resp.status().as_u16()
        ));
    }
    let mut frame_buf = Vec::new();
    while frame_buf.len() < 5 {
        let chunk = stream_resp
            .chunk()
            .await
            .map_err(|_| "Self-check StreamAgentStateUpdates stream interrupted".to_string())?
            .ok_or_else(|| "Self-check StreamAgentStateUpdates stream closed early".to_string())?;
        frame_buf.extend_from_slice(&chunk);
    }
    let frame_flags = frame_buf[0];
    let frame_len = u32::from_be_bytes(frame_buf[1..5].try_into().unwrap()) as usize;
    if frame_flags != 0 || frame_len == 0 || frame_len > 4 * 1024 * 1024 {
        return Err("Self-check StreamAgentStateUpdates returned invalid Connect frame".into());
    }
    while frame_buf.len() < 5 + frame_len {
        let chunk = stream_resp
            .chunk()
            .await
            .map_err(|_| "Self-check StreamAgentStateUpdates payload interrupted".to_string())?
            .ok_or_else(|| "Self-check StreamAgentStateUpdates payload truncated".to_string())?;
        frame_buf.extend_from_slice(&chunk);
    }
    let frame_json: Value = serde_json::from_slice(&frame_buf[5..5 + frame_len])
        .map_err(|_| "Self-check StreamAgentStateUpdates frame is not valid JSON".to_string())?;
    if frame_json["update"]["conversationId"].as_str() != Some(casc_id.as_str()) {
        return Err("Self-check StreamAgentStateUpdates conversationId mismatch".into());
    }
    drop(stream_resp);

    // 15..=20: Trajectory query, stop, and cleanup RPCs.
    let all_traj = call_ok("GetAllCascadeTrajectories", json!({})).await?;
    if all_traj["trajectorySummaries"][&casc_id].is_null() {
        return Err("Self-check GetAllCascadeTrajectories missing created cascade".into());
    }
    call_ok(
        "GetCascadeTrajectory",
        json!({
            "cascadeId": casc_id,
            "trajectoryVerbosity": "CLIENT_TRAJECTORY_VERBOSITY_PROD_UI"
        }),
    )
    .await?;
    call_ok(
        "GetCascadeTrajectorySteps",
        json!({"cascadeId": casc_id, "stepOffset": 0}),
    )
    .await?;
    call_ok("ForceStopCascadeTree", json!({"conversationId": casc_id})).await?;
    call_ok("DeleteCascadeTrajectory", json!({"cascadeId": casc_id})).await?;
    call_ok("DeleteProject", json!({"id": proj_id})).await?;

    // 21..=35: Registered-handler probes for the remaining RPCs (sending `"{"`
    // triggers Connect's generated JSON unmarshaler before any auth/model/side-effect
    // logic runs, returning HTTP 400 `invalid_argument` iff the RPC is registered).
    for &method in REGISTERED_ONLY_RPCS {
        let response = http
            .post(format!("{base}/{method}"))
            .header("Content-Type", "application/json")
            .header("Connect-Protocol-Version", "1")
            .header("x-codeium-csrf-token", csrf)
            .body("{")
            .send()
            .await
            .map_err(|_| format!("Self-check RPC probe {method} failed to connect"))?;
        if response.status().as_u16() != 400 {
            return Err(format!(
                "Self-check RPC {method} is missing or incompatible (HTTP {})",
                response.status().as_u16()
            ));
        }
        let bytes = response
            .bytes()
            .await
            .map_err(|_| format!("Self-check RPC {method} error body interrupted"))?;
        let err_json: Value = serde_json::from_slice(&bytes)
            .map_err(|_| format!("Self-check RPC {method} returned non-JSON error"))?;
        if err_json["code"].as_str() != Some("invalid_argument") {
            return Err(format!(
                "Self-check RPC {method} returned unexpected Connect code {:?}",
                err_json["code"]
            ));
        }
    }
    Ok(())
}

fn activate_staged(stage: &Path, dest: &Path, parent: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(stage, std::fs::Permissions::from_mode(0o700))
            .map_err(|_| "Cannot make Antigravity server executable")?;
    }
    std::fs::rename(stage, dest).map_err(|_| "Cannot activate Antigravity server")?;
    sync_parent_dir(parent)
}

/// On Unix, syncing the directory flushes the renamed directory entry. On
/// Windows, `File::open` on a directory lacks `FILE_FLAG_BACKUP_SEMANTICS` and
/// `FlushFileBuffers` on a directory handle fails with `ERROR_ACCESS_DENIED`;
/// the staged file handle was already flushed with `sync_all` before `rename`.
fn sync_parent_dir(parent: &Path) -> Result<(), String> {
    #[cfg(unix)]
    std::fs::File::open(parent)
        .and_then(|f| f.sync_all())
        .map_err(|_| "Cannot flush Antigravity installation")?;
    #[cfg(not(unix))]
    let _ = parent;
    Ok(())
}

/// Unpacks `resources\bin\language_server.exe` from `$PLUGINSDIR\app-64.7z`
/// inside the official Electron-builder NSIS `.exe` installer.
fn extract_windows_server(installer: &Path, dest_stage: &Path) -> Result<(), String> {
    let mut file = std::fs::File::open(installer)
        .map_err(|_| "Cannot open staged Antigravity Windows installer")?;
    let len = file
        .metadata()
        .map_err(|_| "Cannot inspect Antigravity Windows installer")?
        .len();
    let (sevenz_offset, sevenz_len) = locate_nsis_app_7z(&mut file, len)?;
    extract_7z_entry(&mut file, sevenz_offset, sevenz_len, dest_stage)
}

fn locate_nsis_app_7z(file: &mut std::fs::File, file_len: u64) -> Result<(u64, u64), String> {
    if file_len < NSIS_ALIGN + NSIS_FIRSTHEADER_SIZE || file_len > MAX_BINARY as u64 {
        return Err("Invalid Antigravity Windows installer size".into());
    }
    let scan_limit = file_len
        .saturating_sub(NSIS_FIRSTHEADER_SIZE)
        .min(NSIS_MAX_STUB);
    let mut header = None;
    let mut fh_buf = [0u8; NSIS_FIRSTHEADER_SIZE as usize];
    for fh_offset in (NSIS_ALIGN..=scan_limit).step_by(NSIS_ALIGN as usize) {
        file.seek(SeekFrom::Start(fh_offset))
            .and_then(|_| file.read_exact(&mut fh_buf))
            .map_err(|_| "Cannot read Antigravity Windows installer header")?;
        let flags = u32::from_le_bytes(fh_buf[0..4].try_into().unwrap());
        let siginfo = u32::from_le_bytes(fh_buf[4..8].try_into().unwrap());
        let data_len = u32::from_le_bytes(fh_buf[24..28].try_into().unwrap()) as u64;
        if siginfo == NSIS_SIGINFO
            && &fh_buf[8..20] == NSIS_MAGIC
            && data_len >= NSIS_FIRSTHEADER_SIZE + 8
            && fh_offset
                .checked_add(data_len)
                .is_some_and(|end| end <= file_len)
        {
            header = Some((fh_offset, flags, data_len));
            break;
        }
    }
    let (fh_offset, flags, data_len) =
        header.ok_or("Invalid Antigravity Windows NSIS installer header")?;
    let data_end = fh_offset + data_len;
    let blocks_end = if (flags & NSIS_FLAG_NO_CRC) == 0 {
        let crc_pos = data_end
            .checked_sub(4)
            .filter(|&pos| pos >= fh_offset + NSIS_FIRSTHEADER_SIZE && pos >= NSIS_ALIGN)
            .ok_or("Invalid Antigravity Windows NSIS trailer")?;
        verify_nsis_crc(file, NSIS_ALIGN, crc_pos)?;
        crc_pos
    } else {
        data_end
    };

    let mut pos = fh_offset + NSIS_FIRSTHEADER_SIZE;
    let mut block_idx = 0usize;
    let mut found_7z = None;
    while pos < blocks_end {
        if block_idx >= NSIS_MAX_BLOCKS || blocks_end - pos < 4 {
            return Err("Invalid Antigravity Windows NSIS datablocks".into());
        }
        let mut hdr = [0u8; 4];
        file.seek(SeekFrom::Start(pos))
            .and_then(|_| file.read_exact(&mut hdr))
            .map_err(|_| "Cannot read Antigravity Windows NSIS datablock")?;
        let raw = u32::from_le_bytes(hdr);
        let compressed = (raw & 0x8000_0000) != 0;
        let payload_len = (raw & 0x7FFF_FFFF) as u64;
        let payload_pos = pos + 4;
        let next_pos = payload_pos
            .checked_add(payload_len)
            .filter(|&end| end <= blocks_end)
            .ok_or("Truncated Antigravity Windows NSIS datablock")?;
        if block_idx >= 1 && !compressed && payload_len >= 32 && found_7z.is_none() {
            let mut sig = [0u8; 32];
            file.seek(SeekFrom::Start(payload_pos))
                .and_then(|_| file.read_exact(&mut sig))
                .map_err(|_| "Cannot inspect Antigravity Windows 7z payload")?;
            if &sig[0..8] == SEVENZ_HEADER {
                let start_crc = u32::from_le_bytes(sig[8..12].try_into().unwrap());
                let next_off = u64::from_le_bytes(sig[12..20].try_into().unwrap());
                let next_size = u64::from_le_bytes(sig[20..28].try_into().unwrap());
                if crc32fast::hash(&sig[12..32]) == start_crc
                    && 32u64
                        .checked_add(next_off)
                        .and_then(|n| n.checked_add(next_size))
                        == Some(payload_len)
                    && archive_has_windows_server(file, payload_pos, payload_len)
                {
                    found_7z = Some((payload_pos, payload_len));
                }
            }
        }
        pos = next_pos;
        block_idx += 1;
    }
    if pos != blocks_end {
        return Err("Corrupt Antigravity Windows NSIS datablocks".into());
    }
    found_7z.ok_or_else(|| {
        "Antigravity Windows installer does not contain app-64.7z server payload".into()
    })
}

fn verify_nsis_crc(file: &mut std::fs::File, start: u64, crc_pos: u64) -> Result<(), String> {
    file.seek(SeekFrom::Start(start))
        .map_err(|_| "Cannot verify Antigravity Windows NSIS checksum")?;
    let mut hasher = crc32fast::Hasher::new();
    let mut remaining = crc_pos - start;
    let mut buf = [0u8; 64 * 1024];
    while remaining > 0 {
        let step = (remaining as usize).min(buf.len());
        let n = file
            .read(&mut buf[..step])
            .map_err(|_| "Cannot verify Antigravity Windows NSIS checksum")?;
        if n == 0 {
            return Err("Truncated Antigravity Windows NSIS payload".into());
        }
        hasher.update(&buf[..n]);
        remaining -= n as u64;
    }
    let mut expected = [0u8; 4];
    file.read_exact(&mut expected)
        .map_err(|_| "Cannot read Antigravity Windows NSIS checksum")?;
    if hasher.finalize() != u32::from_le_bytes(expected) {
        return Err("Antigravity Windows installer NSIS checksum failed".into());
    }
    Ok(())
}

fn is_windows_server_entry(name: &str) -> bool {
    let mut parts = name.split(['/', '\\']);
    matches!(
        (parts.next(), parts.next(), parts.next(), parts.next()),
        (
            Some("resources"),
            Some("bin"),
            Some("language_server.exe"),
            None
        )
    )
}

fn archive_has_windows_server(file: &mut std::fs::File, offset: u64, len: u64) -> bool {
    let mut section = SectionReader::new(file, offset, len);
    let Ok(archive) = sevenz_rust2::Archive::read(&mut section, &sevenz_rust2::Password::empty())
    else {
        return false;
    };
    archive
        .files
        .iter()
        .any(|entry| !entry.is_directory && is_windows_server_entry(&entry.name))
}

fn extract_7z_entry(
    file: &mut std::fs::File,
    offset: u64,
    len: u64,
    dest_stage: &Path,
) -> Result<(), String> {
    let mut section = SectionReader::new(file, offset, len);
    let password = sevenz_rust2::Password::empty();
    let archive = sevenz_rust2::Archive::read(&mut section, &password)
        .map_err(|_| "Cannot read Antigravity Windows 7z archive")?;
    let (file_index, target) = archive
        .files
        .iter()
        .enumerate()
        .find(|(_, entry)| !entry.is_directory && is_windows_server_entry(&entry.name))
        .ok_or("Antigravity Windows archive is missing language_server.exe")?;
    if !target.has_stream || target.size == 0 || target.size > MAX_BINARY as u64 {
        return Err("Invalid Antigravity Windows server size in archive".into());
    }
    let expected_size = target.size;
    let block_index = archive
        .stream_map
        .file_block_index
        .get(file_index)
        .and_then(|idx| *idx)
        .ok_or("Antigravity Windows server entry has no data block")?;
    let first_file_in_block = *archive
        .stream_map
        .block_first_file_index
        .get(block_index)
        .ok_or("Invalid Antigravity Windows archive stream map")?;
    let block_unpack = archive
        .blocks
        .get(block_index)
        .map(sevenz_rust2::Block::get_unpack_size)
        .ok_or("Antigravity Windows server data block is missing")?;
    if block_unpack > MAX_SOLID_BLOCK {
        return Err("Antigravity Windows archive block is too large".into());
    }

    let mut out = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(dest_stage)
        .map_err(|_| "Cannot stage Antigravity server")?;

    let mut current_index = first_file_in_block;
    let mut skipped_bytes = 0u64;
    let mut extracted = false;
    let mut buf = [0u8; 64 * 1024];

    sevenz_rust2::BlockDecoder::new(1, block_index, &archive, &password, &mut section)
        .for_each_entries(&mut |entry, reader| {
            let idx = current_index;
            current_index += 1;
            if idx < file_index {
                loop {
                    let n = reader.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    skipped_bytes += n as u64;
                    if skipped_bytes > MAX_SOLID_BLOCK {
                        return Err(std::io::Error::other("Solid block limit exceeded").into());
                    }
                }
                return Ok(true);
            }
            if idx != file_index || !is_windows_server_entry(&entry.name) {
                return Err(std::io::Error::other("Unexpected archive entry order").into());
            }
            let mut written = 0u64;
            loop {
                let n = reader.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                written += n as u64;
                if written > expected_size || written > MAX_BINARY as u64 {
                    return Err(std::io::Error::other("Extracted server exceeds size").into());
                }
                out.write_all(&buf[..n])?;
            }
            if written != expected_size {
                return Err(std::io::Error::other("Truncated extracted server stream").into());
            }
            extracted = true;
            Ok(false)
        })
        .map_err(|_| "Cannot extract Antigravity Windows server binary")?;

    if !extracted {
        return Err("Antigravity Windows server binary was not extracted".into());
    }
    out.sync_all()
        .map_err(|_| "Cannot flush Antigravity server".to_string())
}

struct SectionReader<'a> {
    file: &'a mut std::fs::File,
    offset: u64,
    len: u64,
    pos: u64,
}

impl<'a> SectionReader<'a> {
    fn new(file: &'a mut std::fs::File, offset: u64, len: u64) -> Self {
        Self {
            file,
            offset,
            len,
            pos: 0,
        }
    }
}

impl Read for SectionReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.pos >= self.len {
            return Ok(0);
        }
        let abs = self
            .offset
            .checked_add(self.pos)
            .ok_or_else(|| std::io::Error::other("SectionReader offset overflow"))?;
        self.file.seek(SeekFrom::Start(abs))?;
        let cap = ((self.len - self.pos) as usize).min(buf.len());
        let n = self.file.read(&mut buf[..cap])?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for SectionReader<'_> {
    fn seek(&mut self, style: SeekFrom) -> std::io::Result<u64> {
        let next = match style {
            SeekFrom::Start(pos) => Some(pos),
            SeekFrom::Current(delta) => self.pos.checked_add_signed(delta),
            SeekFrom::End(delta) => self.len.checked_add_signed(delta),
        }
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "Invalid seek"))?;
        self.pos = next;
        Ok(self.pos)
    }
}

async fn read_small(mut response: reqwest::Response) -> Result<Value, String> {
    if !response.status().is_success() {
        return Err("Antigravity release listing was refused".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Antigravity release listing was interrupted")?
    {
        if bytes.len() + chunk.len() > 1024 * 1024 {
            return Err("Antigravity release list is too large".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| "Invalid Antigravity release JSON".into())
}

struct Stage(PathBuf);
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use tokio::io::AsyncReadExt;

    use super::*;

    const WINDOWS_ARCHIVE_ENTRY: &str = "resources/bin/language_server.exe";

    fn build_7z_archive(entries: &[(&str, &[u8])], solid: bool) -> Vec<u8> {
        let mut writer = sevenz_rust2::ArchiveWriter::new(Cursor::new(Vec::new())).unwrap();
        if solid && !entries.is_empty() {
            let meta = entries
                .iter()
                .map(|(name, _)| sevenz_rust2::ArchiveEntry::new_file(name))
                .collect();
            let readers = entries
                .iter()
                .map(|(_, data)| sevenz_rust2::SourceReader::new(Cursor::new(*data)))
                .collect();
            writer.push_archive_entries(meta, readers).unwrap();
        } else {
            for (name, data) in entries {
                writer
                    .push_archive_entry(
                        sevenz_rust2::ArchiveEntry::new_file(name),
                        Some(Cursor::new(*data)),
                    )
                    .unwrap();
            }
        }
        writer.finish().unwrap().into_inner()
    }

    fn build_nsis_installer(blocks: &[(bool, &[u8])], trailing_cert: &[u8]) -> Vec<u8> {
        let mut out = vec![0x4Du8; 1024]; // 2 * 512-byte PE stub prefix
        let fh_offset = out.len();
        out.resize(fh_offset + NSIS_FIRSTHEADER_SIZE as usize, 0);
        // Script header block (block 0, marked compressed like real NSIS script header)
        let script_hdr = b"synthetic-nsis-script-header";
        out.extend_from_slice(&((script_hdr.len() as u32) | 0x8000_0000).to_le_bytes());
        out.extend_from_slice(script_hdr);
        for (compressed, payload) in blocks {
            let mut len = payload.len() as u32;
            if *compressed {
                len |= 0x8000_0000;
            }
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(payload);
        }
        let data_len = (out.len() - fh_offset + 4) as u32;
        out[fh_offset..fh_offset + 4].copy_from_slice(&0u32.to_le_bytes());
        out[fh_offset + 4..fh_offset + 8].copy_from_slice(&NSIS_SIGINFO.to_le_bytes());
        out[fh_offset + 8..fh_offset + 20].copy_from_slice(NSIS_MAGIC);
        out[fh_offset + 20..fh_offset + 24]
            .copy_from_slice(&(script_hdr.len() as u32).to_le_bytes());
        out[fh_offset + 24..fh_offset + 28].copy_from_slice(&data_len.to_le_bytes());
        let crc = crc32fast::hash(&out[NSIS_ALIGN as usize..]);
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(trailing_cert);
        out
    }

    #[test]
    fn upgrading_keeps_the_old_installation_until_the_new_one_exists() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join(".antigravity-server/bin");
        let old = root.join(PREVIOUS_VERSION).join(binary_name(cfg!(windows)));
        let new = entry_at(home.path());
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, "previous installation").unwrap();
        assert_eq!(candidate_at(home.path()), old);
        std::fs::create_dir_all(new.parent().unwrap()).unwrap();
        std::fs::write(&new, "corrupt new installation").unwrap();
        assert_eq!(candidate_at(home.path()), new);
        assert!(verify(&new).is_err());
        assert_eq!(
            std::fs::read_to_string(&old).unwrap(),
            "previous installation"
        );
        if let Ok(spec) = platform() {
            assert_eq!(
                version_for_checksum(spec.binary_sha256).unwrap(),
                Some(VERSION)
            );
            assert_eq!(version_for_checksum("unknown").unwrap(), None);
            if let Some(old_digest) = spec.previous_binary_sha256 {
                assert_eq!(
                    version_for_checksum(old_digest).unwrap(),
                    Some(PREVIOUS_VERSION)
                );
            }
        }
    }

    #[test]
    fn windows_entry_naming_and_platform_pins_are_verified() {
        let dir = tempfile::tempdir().unwrap();
        let win_entry = entry_at_for(true, dir.path());
        assert!(win_entry.ends_with(format!("{VERSION}/language_server.exe")));
        let unix_entry = entry_at_for(false, dir.path());
        assert!(unix_entry.ends_with(format!("{VERSION}/language_server")));

        let win_old = dir
            .path()
            .join(".antigravity-server/bin")
            .join(PREVIOUS_VERSION)
            .join("language_server.exe");
        std::fs::create_dir_all(win_old.parent().unwrap()).unwrap();
        std::fs::write(&win_old, "prev").unwrap();
        assert_eq!(candidate_at_for(true, dir.path()), win_old);

        let win = platform_for("windows", "x86_64").unwrap();
        assert_eq!(win.source.subpath(), "windows-x64/Antigravity-x64.exe");
        assert_eq!(
            version_for_checksum_on(
                win,
                "11ae03b090e9fb548f99d8547aeab030d2a8dba9cc03aff897e23f6a1977956b"
            ),
            Some(VERSION)
        );
        assert_eq!(version_for_checksum_on(win, "unknown"), None);
        assert!(platform_for("windows", "aarch64").is_err());
        assert!(platform_for("macos", "aarch64").is_err());
    }

    #[test]
    fn releases_are_pinned_and_newer_unverified_versions_are_not_selected() {
        let rows = json!([{"version":"99.0.0","execution_id":"unknown"}, {"version":VERSION,"execution_id":EXECUTION}]);
        if platform().is_ok() {
            assert_eq!(pinned_report(&rows).unwrap()["version"], VERSION);
        }
        assert!(pinned_report(&json!([{"version":VERSION,"execution_id":"replaced"}])).is_err());
        assert!(pinned_report(&json!([])).is_err());
        assert!(pinned_report(&json!({})).is_err());
        let home = tempfile::tempdir().unwrap();
        assert!(entry_at(home.path()).starts_with(home.path()));
        assert!(!entry_at(home.path()).exists());
    }

    #[test]
    fn home_order_prefers_userprofile_on_windows_and_home_on_unix() {
        assert_eq!(
            home_from(
                true,
                Some(r"C:\msys\home\me".into()),
                Some(r"C:\Users\me".into())
            ),
            Some(PathBuf::from(r"C:\Users\me"))
        );
        assert_eq!(
            home_from(
                false,
                Some("/home/me".into()),
                Some("/other/profile".into())
            ),
            Some(PathBuf::from("/home/me"))
        );
        assert_eq!(
            home_from(
                true,
                Some(r"C:\Users\fallback".into()),
                Some("relative".into())
            ),
            Some(PathBuf::from(r"C:\Users\fallback"))
        );
        assert_eq!(
            home_from(
                false,
                Some("relative".into()),
                Some("/home/fallback".into())
            ),
            Some(PathBuf::from("/home/fallback"))
        );
        assert_eq!(home_from(true, Some("relative".into()), None), None);
        assert_eq!(home_from(false, Some("relative".into()), None), None);
    }

    #[test]
    fn extracts_windows_server_from_nsis_7z_and_rejects_corrupt_containers() {
        let dir = tempfile::tempdir().unwrap();
        let expected_binary = b"MZ-pinned-windows-language-server-payload-2.22.0";

        // 1. Solid 7z archive inside NSIS with an earlier unrelated 7z plugin,
        // preceding & trailing Electron files, and trailing Authenticode bytes.
        let unrelated_7z = build_7z_archive(&[("plugin/System.dll", b"helper")], false);
        let app_7z = build_7z_archive(
            &[
                ("Antigravity.exe", b"electron-shell-binary"),
                (WINDOWS_ARCHIVE_ENTRY, expected_binary),
                ("resources/app.asar", b"asar-payload-after-server"),
            ],
            true,
        );
        let nsis_bytes = build_nsis_installer(
            &[
                (true, b"compressed-nsis-plugin-dll"),
                (false, &unrelated_7z),
                (false, &app_7z),
                (false, b"uninstaller-stub"),
            ],
            b"WIN_CERTIFICATE_AUTHENTICODE_TRAILER",
        );
        let installer_path = dir.path().join("Antigravity-x64.exe");
        std::fs::write(&installer_path, &nsis_bytes).unwrap();

        let stage_path = dir.path().join(".download-test");
        extract_windows_server(&installer_path, &stage_path).unwrap();
        let dest_path = dir.path().join("language_server.exe");
        activate_staged(&stage_path, &dest_path, dir.path()).unwrap();
        assert_eq!(std::fs::read(&dest_path).unwrap(), expected_binary);
        assert!(!stage_path.exists());

        // 2. Non-solid 7z with backslash entry separator also extracts cleanly.
        let backslash_7z = build_7z_archive(
            &[(r"resources\bin\language_server.exe", expected_binary)],
            false,
        );
        let backslash_nsis = build_nsis_installer(&[(false, &backslash_7z)], b"");
        let backslash_installer = dir.path().join("backslash.exe");
        std::fs::write(&backslash_installer, &backslash_nsis).unwrap();
        let backslash_stage = dir.path().join(".download-backslash");
        extract_windows_server(&backslash_installer, &backslash_stage).unwrap();
        assert_eq!(std::fs::read(&backslash_stage).unwrap(), expected_binary);

        // 3. Corrupt NSIS payload byte fails NSIS CRC-32 before unpacking.
        let mut corrupt_crc = nsis_bytes.clone();
        corrupt_crc[1200] ^= 0xFF;
        let corrupt_installer = dir.path().join("corrupt.exe");
        std::fs::write(&corrupt_installer, &corrupt_crc).unwrap();
        assert!(
            extract_windows_server(&corrupt_installer, &dir.path().join(".bad-crc"))
                .unwrap_err()
                .contains("NSIS checksum")
        );

        // 4. Archive without language_server.exe is rejected.
        let missing_entry_nsis = build_nsis_installer(&[(false, &unrelated_7z)], b"");
        let missing_installer = dir.path().join("missing-entry.exe");
        std::fs::write(&missing_installer, &missing_entry_nsis).unwrap();
        assert!(
            extract_windows_server(&missing_installer, &dir.path().join(".missing"))
                .unwrap_err()
                .contains("app-64.7z")
        );

        // 5. Non-NSIS executable is rejected.
        let non_nsis = dir.path().join("plain.exe");
        std::fs::write(&non_nsis, vec![0x90u8; 2048]).unwrap();
        assert!(extract_windows_server(&non_nsis, &dir.path().join(".plain")).is_err());
    }

    #[test]
    fn real_windows_installer_when_supplied_matches_pinned_checksums() {
        let Some(path) = std::env::var_os("SYNCHORD_TEST_WIN_INSTALLER") else {
            return;
        };
        let installer = PathBuf::from(path);
        let spec = platform_for("windows", "x86_64").unwrap();
        let SourceKind::WindowsNsis {
            installer_sha256, ..
        } = spec.source
        else {
            panic!("expected WindowsNsis");
        };
        assert_eq!(checksum(&installer).unwrap(), installer_sha256);
        let dir = tempfile::tempdir().unwrap();
        let stage = dir.path().join("language_server.exe");
        extract_windows_server(&installer, &stage).unwrap();
        assert_eq!(stage.metadata().unwrap().len(), 165_675_008);
        assert_eq!(checksum(&stage).unwrap(), spec.binary_sha256);
    }

    #[test]
    fn latest_report_selects_highest_semver_and_verifies_known_release_ids() {
        let rows = json!([
            {"version": PREVIOUS_VERSION, "execution_id": "6046815158665216"},
            {"version": VERSION, "execution_id": EXECUTION},
            {"version": LATEST_REVIEWED_VERSION, "execution_id": LATEST_REVIEWED_EXECUTION}
        ]);
        if platform().is_ok() {
            let latest = latest_report(&rows).unwrap();
            assert_eq!(latest["version"], LATEST_REVIEWED_VERSION);
            assert_eq!(latest["execution_id"], LATEST_REVIEWED_EXECUTION);

            let future_rows = json!([
                {"version": VERSION, "execution_id": EXECUTION},
                {"version": LATEST_REVIEWED_VERSION, "execution_id": LATEST_REVIEWED_EXECUTION},
                {"version": "2.30.0", "execution_id": "7777777777777777"}
            ]);
            let future = latest_report(&future_rows).unwrap();
            assert_eq!(future["version"], "2.30.0");
            assert_eq!(future["execution_id"], "7777777777777777");
        }
        assert!(
            latest_report(&json!([
                {"version": LATEST_REVIEWED_VERSION, "execution_id": "9999999999999999"}
            ]))
            .is_err()
        );
        assert!(
            latest_report(&json!([
                {"version": "2.30.0", "execution_id": "not-digits"}
            ]))
            .is_err()
        );
    }

    #[test]
    fn active_and_rollback_version_markers_switch_and_restore_cleanly() {
        let home = tempfile::tempdir().unwrap();
        let bin_root = home.path().join(".antigravity-server/bin");
        let v222 = entry_at_version_for(false, home.path(), VERSION);
        let v226 = entry_at_version_for(false, home.path(), LATEST_REVIEWED_VERSION);
        std::fs::create_dir_all(v222.parent().unwrap()).unwrap();
        std::fs::create_dir_all(v226.parent().unwrap()).unwrap();
        std::fs::write(&v222, b"server-2.22.0").unwrap();
        std::fs::write(&v226, b"server-2.26.0").unwrap();

        assert_eq!(rollback_version_at_for(false, home.path()), None);
        record_active_and_rollback(&bin_root, LATEST_REVIEWED_VERSION, Some(VERSION)).unwrap();
        assert_eq!(entry_at_for(false, home.path()), v226);
        assert_eq!(candidate_at_for(false, home.path()), v226);
        assert_eq!(
            rollback_version_at_for(false, home.path()),
            Some(VERSION.to_owned())
        );

        // Simulate rollback to 2.22.0
        write_atomic_text(&bin_root.join(ACTIVE_VERSION_FILE), &format!("{VERSION}\n")).unwrap();
        let _ = std::fs::remove_file(bin_root.join(ROLLBACK_VERSION_FILE));
        assert_eq!(entry_at_for(false, home.path()), v222);
        assert_eq!(candidate_at_for(false, home.path()), v222);
        assert_eq!(rollback_version_at_for(false, home.path()), None);
    }

    #[test]
    fn gcs_crc32c_and_executable_headers_are_verified() {
        let crc = crc32c_update(0xFFFF_FFFF, b"123456789") ^ 0xFFFF_FFFF;
        assert_eq!(crc, 0xE306_9283);
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            "x-goog-hash",
            "crc32c=4waSgw==, md5=rL0Y20zC+Fzt72VPzMSk2A=="
                .parse()
                .unwrap(),
        );
        assert_eq!(parse_gcs_crc32c(&headers), Some(0xE306_9283));

        let dir = tempfile::tempdir().unwrap();
        let elf_x64 = dir.path().join("elf-x64");
        let mut elf_bytes = [0u8; 64];
        elf_bytes[0..4].copy_from_slice(b"\x7FELF");
        elf_bytes[4] = 2;
        elf_bytes[5] = 1;
        elf_bytes[18..20].copy_from_slice(&62u16.to_le_bytes());
        std::fs::write(&elf_x64, elf_bytes).unwrap();
        assert!(validate_executable_header(&elf_x64, "linux", "x86_64").is_ok());
        assert!(validate_executable_header(&elf_x64, "linux", "aarch64").is_err());

        let pe_x64 = dir.path().join("pe-x64.exe");
        let mut pe_bytes = [0u8; 128];
        pe_bytes[0..2].copy_from_slice(b"MZ");
        pe_bytes[60..64].copy_from_slice(&64u32.to_le_bytes());
        pe_bytes[64..68].copy_from_slice(b"PE\0\0");
        pe_bytes[68..70].copy_from_slice(&0x8664u16.to_le_bytes());
        std::fs::write(&pe_x64, pe_bytes).unwrap();
        assert!(validate_executable_header(&pe_x64, "windows", "x86_64").is_ok());
        assert!(validate_executable_header(&elf_x64, "windows", "x86_64").is_err());
    }

    #[tokio::test]
    async fn self_check_verifies_all_34_rpcs_and_rejects_missing_method() {
        async fn spawn_mock_server(missing_method: Option<&'static str>) -> u16 {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            tokio::spawn(async move {
                let mut last_proj_id = String::new();
                let mut last_casc_id = String::new();
                while let Ok((mut stream, _)) = listener.accept().await {
                    let mut buf = vec![0u8; 16 * 1024];
                    let Ok(n) = stream.read(&mut buf).await else {
                        continue;
                    };
                    if n == 0 {
                        continue;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");
                    let path = first_line.split_whitespace().nth(1).unwrap_or("");
                    let method = path.rsplit('/').next().unwrap_or("");
                    let body_start = buf[..n]
                        .windows(4)
                        .position(|w| w == b"\r\n\r\n")
                        .map(|p| p + 4)
                        .unwrap_or(n);
                    let body = &buf[body_start..n];

                    if missing_method == Some(method) {
                        let resp = b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                        let _ = stream.write_all(resp).await;
                        continue;
                    }

                    if method == "StreamAgentStateUpdates" {
                        let frame_json = serde_json::to_vec(&json!({
                            "update": {"conversationId": last_casc_id}
                        }))
                        .unwrap();
                        let mut frame = vec![0u8];
                        frame.extend_from_slice(&(frame_json.len() as u32).to_be_bytes());
                        frame.extend_from_slice(&frame_json);
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/connect+json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            frame.len()
                        );
                        let _ = stream.write_all(hdr.as_bytes()).await;
                        let _ = stream.write_all(&frame).await;
                        continue;
                    }

                    if body == b"{" {
                        let payload = br#"{"code":"invalid_argument","message":"unexpected EOF"}"#;
                        let hdr = format!(
                            "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            payload.len()
                        );
                        let _ = stream.write_all(hdr.as_bytes()).await;
                        let _ = stream.write_all(payload).await;
                        continue;
                    }

                    let parsed: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
                    if method == "CreateProject" {
                        if let Some(id) = parsed["project"]["id"].as_str() {
                            last_proj_id = id.to_owned();
                        }
                    } else if method == "StartCascade"
                        && let Some(id) = parsed["cascadeId"].as_str()
                    {
                        last_casc_id = id.to_owned();
                    }
                    let reply = match method {
                        "GetUserStatus" => json!({"userStatus": {}}),
                        "GetTokenBase" => json!({"tokenBase": "0"}),
                        "ReadProject" => json!({"project": {"id": last_proj_id}}),
                        "GetAllCascadeTrajectories" => {
                            json!({"trajectorySummaries": {&last_casc_id: {}}})
                        }
                        _ => json!({}),
                    };
                    let bytes = serde_json::to_vec(&reply).unwrap();
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        bytes.len()
                    );
                    let _ = stream.write_all(hdr.as_bytes()).await;
                    let _ = stream.write_all(&bytes).await;
                }
            });
            port
        }

        let dir = tempfile::tempdir().unwrap();
        let http = reqwest::Client::new();
        let ok_port = spawn_mock_server(None).await;
        verify_rpc_surface(&http, ok_port, "test-csrf", dir.path())
            .await
            .unwrap();

        let bad_port = spawn_mock_server(Some("RevertToCascadeStep")).await;
        let err = verify_rpc_surface(&http, bad_port, "test-csrf", dir.path())
            .await
            .unwrap_err();
        assert!(err.contains("RevertToCascadeStep"), "{err}");
    }
}

#[cfg(test)]
#[test]
fn install_metadata_replacement_survives_process_kills() {
    crate::state_crash_tests::file(|root, generation| {
        let path = root.join(ACTIVE_VERSION_FILE);
        write_atomic_text(&path, &format!("{generation}\n")).unwrap();
        path
    });
}
