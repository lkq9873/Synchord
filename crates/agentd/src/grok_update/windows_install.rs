//! A Windows computer without Grok Build.
//!
//! `install.ps1` (read 2026-10-26, not executed) downloads
//! `grok-<version>-windows-x86_64.exe` or `windows-aarch64.exe` from
//! `https://x.ai/cli`, falling back to the public GCS bucket, and copies
//! that file to `%USERPROFILE%\.grok\bin\grok.exe` and `agent.exe`. It does
//! not publish a SHA-256 of that exe. The object store does publish an MD5,
//! as `etag` and `x-goog-hash: md5=`. This downloads that file, requires the
//! two checksums to agree, checks the PE header, and copies it to those two
//! names. It writes `[cli] installer = "internal"` so a later check can read
//! `grok update`. It does not run PowerShell, does not change the execution
//! policy, and does not edit the user PATH: that write goes to the real
//! user's environment, not to a redirected `USERPROFILE`. Grove, the bundled
//! MinGit and the completion script are the installer's best-effort extras;
//! a missing one is not a failed install there either.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::sync::{Mutex, watch};

use synchord_protocol::{AgentInstallationOffer, AgentUpdateIssue as Issue};

use crate::agent_registry::resolve_executable_entry;
use crate::agent_update::has_command;

const PRIMARY: &str = "https://x.ai/cli";
const FALLBACK: &str = "https://storage.googleapis.com/grok-build-public-artifacts/cli";
/// What the script calls the official installer, when no artifact URL is
/// known yet. The bytes that are installed are the exe, not this file.
const INSTALLER_PAGE: &str = "https://x.ai/cli/install.ps1";
/// The Linux script's decoded-body cap, applied here to the exe itself.
const MAX_BYTES: u64 = 512 * 1024 * 1024;

pub(super) fn platform(arch: &str) -> Option<&'static str> {
    match arch {
        "x86_64" | "x86" => Some("windows-x86_64"),
        "aarch64" => Some("windows-aarch64"),
        _ => None,
    }
}

pub(super) fn entry_for(home: &Path, arch: &str, overridden: bool) -> Result<PathBuf, Issue> {
    if overridden || platform(arch).is_none() || !home.is_absolute() {
        return Err(Issue::NotFound);
    }
    Ok(home.join(".grok").join("bin").join("grok.exe"))
}

pub(super) fn destination() -> Result<PathBuf, Issue> {
    let set = |key: &str| std::env::var_os(key).is_some_and(|value| !value.is_empty());
    let home = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or(Issue::NotFound)?;
    entry_for(
        &home,
        std::env::consts::ARCH,
        set("SYNCHORD_GROK_PATH") || set("GROK_HOME") || set("GROK_BIN_DIR"),
    )
}

pub(super) fn artifact_file(version: &str, platform_name: &str) -> Result<String, Issue> {
    if super::super::stable_version(version).is_none()
        || !matches!(platform_name, "windows-x86_64" | "windows-aarch64")
    {
        return Err(Issue::InvalidReport);
    }
    Ok(format!("grok-{version}-{platform_name}.exe"))
}

fn artifact_url(base: &str, file: &str) -> Result<String, Issue> {
    if !matches!(base, PRIMARY | FALLBACK)
        || file.contains('/')
        || file.contains('\\')
        || file.contains("..")
    {
        return Err(Issue::InvalidReport);
    }
    Ok(format!("{base}/{file}"))
}

struct Artifact {
    url: String,
    md5: String,
    len: u64,
}

/// The last HTTP response in a `curl --head --location` transcript.
pub(super) fn final_response(headers: &str) -> &str {
    let bytes = headers.as_bytes();
    let mut last = headers;
    let mut index = 0;
    while let Some(found) = headers[index..].find("HTTP/") {
        let at = index + found;
        if at == 0 || bytes[at - 1] == b'\n' {
            last = &headers[at..];
        }
        index = at + 5;
    }
    last.trim()
}

fn header_values<'a>(headers: &'a str, name: &str) -> Vec<&'a str> {
    headers
        .lines()
        .filter_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.trim()
                .eq_ignore_ascii_case(name)
                .then(|| value.trim())
                .filter(|value| !value.is_empty())
        })
        .collect()
}

fn is_md5_hex(value: &str) -> bool {
    value.len() == 32 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn unquote_etag(value: &str) -> Option<String> {
    let value = value.trim();
    if value.starts_with("W/") {
        return None;
    }
    let value = value.trim_matches('"').to_ascii_lowercase();
    is_md5_hex(&value).then_some(value)
}

fn decode_md5_b64(value: &str) -> Option<String> {
    let bytes = base64_decode(value.trim())?;
    if bytes.len() != 16 {
        return None;
    }
    Some(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn base64_decode(input: &str) -> Option<Vec<u8>> {
    let bytes = input.as_bytes();
    if bytes.is_empty() || !bytes.len().is_multiple_of(4) {
        return None;
    }
    let value = |byte: u8| -> Option<u8> {
        match byte {
            b'A'..=b'Z' => Some(byte - b'A'),
            b'a'..=b'z' => Some(byte - b'a' + 26),
            b'0'..=b'9' => Some(byte - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.chunks(4) {
        let (a, b) = (value(chunk[0])?, value(chunk[1])?);
        let c_pad = chunk[2] == b'=';
        let d_pad = chunk[3] == b'=';
        if c_pad && !d_pad {
            return None;
        }
        let c = if c_pad { 0 } else { value(chunk[2])? };
        let d = if d_pad { 0 } else { value(chunk[3])? };
        out.push((a << 2) | (b >> 4));
        if !c_pad {
            out.push((b << 4) | (c >> 2));
        }
        if !d_pad {
            out.push((c << 6) | d);
        }
    }
    Some(out)
}

/// MD5 of the exe, from the headers of one response. The etag and
/// `x-goog-hash: md5` must agree when both are present. A weak etag is not a
/// checksum.
pub(super) fn published_md5(headers: &str) -> Result<String, Issue> {
    let headers = final_response(headers);
    let status = headers.lines().next().unwrap_or("");
    if status.split_whitespace().nth(1) != Some("200") {
        return Err(Issue::InvalidReport);
    }
    let etag = header_values(headers, "etag")
        .into_iter()
        .find_map(unquote_etag);
    let mut goog = None;
    for value in header_values(headers, "x-goog-hash") {
        let Some(rest) = value.trim().strip_prefix("md5=") else {
            continue;
        };
        let decoded = decode_md5_b64(rest).ok_or(Issue::InvalidReport)?;
        if goog.replace(decoded).is_some() {
            return Err(Issue::InvalidReport);
        }
    }
    match (etag, goog) {
        (Some(etag), Some(goog)) if etag == goog => Ok(etag),
        (Some(etag), None) => Ok(etag),
        (None, Some(goog)) => Ok(goog),
        _ => Err(Issue::InvalidReport),
    }
}

pub(super) fn published_length(headers: &str) -> Result<u64, Issue> {
    let headers = final_response(headers);
    let raw = header_values(headers, "content-length")
        .into_iter()
        .next()
        .ok_or(Issue::InvalidReport)?;
    let len: u64 = raw.parse().map_err(|_| Issue::InvalidReport)?;
    if len == 0 || len > MAX_BYTES {
        return Err(Issue::InvalidReport);
    }
    Ok(len)
}

/// `[cli] installer = "internal"`, the line the script writes for the stable
/// channel. A `channel` line already under `[cli]` is removed, as the script
/// does when the channel is stable. Every other line stays.
pub(super) fn with_internal_installer(existing: Option<&str>) -> String {
    let line = "installer = \"internal\"";
    let Some(existing) = existing.filter(|text| !text.is_empty()) else {
        return format!("[cli]\r\n{line}\r\n");
    };
    let mut found = false;
    let mut in_cli = false;
    let mut out = String::new();
    for raw in existing.split_inclusive('\n') {
        let had_newline = raw.ends_with('\n');
        let body = raw.trim_end_matches(['\r', '\n']);
        let section = body.starts_with('[') && body.contains(']');
        if section {
            in_cli = cli_header(body);
        }
        if in_cli && !section {
            let name = body.split('=').next().unwrap_or("").trim();
            if name == "installer" || name == "channel" {
                continue;
            }
        }
        push_line(&mut out, body, had_newline);
        if in_cli && section {
            push_line(&mut out, line, true);
            found = true;
        }
    }
    if !found {
        if !out.ends_with("\r\n") {
            out.push_str("\r\n");
        }
        out.push_str("[cli]\r\n");
        out.push_str(line);
        out.push_str("\r\n");
    }
    out
}

fn cli_header(body: &str) -> bool {
    let Some(rest) = body.strip_prefix("[cli]") else {
        return false;
    };
    let rest = rest.trim_start();
    rest.is_empty() || rest.starts_with('#')
}

fn push_line(out: &mut String, body: &str, newline: bool) {
    out.push_str(body);
    if newline {
        out.push_str("\r\n");
    }
}

pub(super) fn is_windows_exe(header: &[u8], at: impl FnOnce(u64) -> Option<[u8; 4]>) -> bool {
    if header.len() < 64 || &header[0..2] != b"MZ" {
        return false;
    }
    let offset = u32::from_le_bytes(header[0x3c..0x40].try_into().unwrap_or([0; 4])) as u64;
    if !(64..4096).contains(&offset) {
        return false;
    }
    at(offset).is_some_and(|mark| &mark == b"PE\0\0")
}

struct Md5 {
    state: [u32; 4],
    bits: u64,
    buffer: [u8; 64],
    used: usize,
}

impl Md5 {
    fn new() -> Self {
        Self {
            state: [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476],
            bits: 0,
            buffer: [0; 64],
            used: 0,
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.bits = self.bits.wrapping_add((data.len() as u64).wrapping_mul(8));
        if self.used > 0 {
            let need = 64 - self.used;
            if data.len() < need {
                self.buffer[self.used..self.used + data.len()].copy_from_slice(data);
                self.used += data.len();
                return;
            }
            self.buffer[self.used..].copy_from_slice(&data[..need]);
            let block = self.buffer;
            self.consume(&block);
            self.used = 0;
            data = &data[need..];
        }
        while data.len() >= 64 {
            let mut block = [0; 64];
            block.copy_from_slice(&data[..64]);
            self.consume(&block);
            data = &data[64..];
        }
        self.buffer[..data.len()].copy_from_slice(data);
        self.used = data.len();
    }

    fn finish(mut self) -> [u8; 16] {
        let mut tail = [0; 128];
        let used = self.used;
        tail[..used].copy_from_slice(&self.buffer[..used]);
        tail[used] = 0x80;
        let index = if used < 56 { 56 } else { 120 };
        tail[index..index + 8].copy_from_slice(&self.bits.to_le_bytes());
        self.consume(&tail[..64]);
        if index == 120 {
            self.consume(&tail[64..128]);
        }
        let mut out = [0; 16];
        for (slot, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(self.state) {
            *slot = word.to_le_bytes();
        }
        out
    }

    fn consume(&mut self, block: &[u8]) {
        const SHIFT: [u32; 64] = [
            7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20,
            5, 9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
            6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
        ];
        const K: [u32; 64] = [
            0xd76a_a478,
            0xe8c7_b756,
            0x2420_70db,
            0xc1bd_ceee,
            0xf57c_0faf,
            0x4787_c62a,
            0xa830_4613,
            0xfd46_9501,
            0x6980_98d8,
            0x8b44_f7af,
            0xffff_5bb1,
            0x895c_d7be,
            0x6b90_1122,
            0xfd98_7193,
            0xa679_438e,
            0x49b4_0821,
            0xf61e_2562,
            0xc040_b340,
            0x265e_5a51,
            0xe9b6_c7aa,
            0xd62f_105d,
            0x0244_1453,
            0xd8a1_e681,
            0xe7d3_fbc8,
            0x21e1_cde6,
            0xc337_07d6,
            0xf4d5_0d87,
            0x455a_14ed,
            0xa9e3_e905,
            0xfcef_a3f8,
            0x676f_02d9,
            0x8d2a_4c8a,
            0xfffa_3942,
            0x8771_f681,
            0x6d9d_6122,
            0xfde5_380c,
            0xa4be_ea44,
            0x4bde_cfa9,
            0xf6bb_4b60,
            0xbebf_bc70,
            0x289b_7ec6,
            0xeaa1_27fa,
            0xd4ef_3085,
            0x0488_1d05,
            0xd9d4_d039,
            0xe6db_99e5,
            0x1fa2_7cf8,
            0xc4ac_5665,
            0xf429_2244,
            0x432a_ff97,
            0xab94_23a7,
            0xfc93_a039,
            0x655b_59c3,
            0x8f0c_cc92,
            0xffef_f47d,
            0x8584_5dd1,
            0x6fa8_7e4f,
            0xfe2c_e6e0,
            0xa301_4314,
            0x4e08_11a1,
            0xf753_7e82,
            0xbd3a_f235,
            0x2ad7_d2bb,
            0xeb86_d391,
        ];
        let mut words = [0u32; 16];
        for (word, chunk) in words.iter_mut().zip(block.as_chunks::<4>().0) {
            *word = u32::from_le_bytes(*chunk);
        }
        let (mut a, mut b, mut c, mut d) =
            (self.state[0], self.state[1], self.state[2], self.state[3]);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | (!b & d), i),
                16..=31 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let next = b.wrapping_add(
                a.wrapping_add(f)
                    .wrapping_add(K[i])
                    .wrapping_add(words[g])
                    .rotate_left(SHIFT[i]),
            );
            a = d;
            d = c;
            c = b;
            b = next;
        }
        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
    }
}

#[cfg(test)]
fn md5_hex(data: &[u8]) -> String {
    let mut hasher = Md5::new();
    hasher.update(data);
    hasher
        .finish()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn md5_file(path: &Path) -> Result<String, Issue> {
    let mut file = std::fs::File::open(path).map_err(|_| Issue::VerificationFailed)?;
    let mut hasher = Md5::new();
    let mut buffer = [0; 64 * 1024];
    loop {
        let read =
            std::io::Read::read(&mut file, &mut buffer).map_err(|_| Issue::VerificationFailed)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finish()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn exe_header_ok(path: &Path) -> bool {
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(_) => return false,
    };
    let mut header = [0; 64];
    if std::io::Read::read(&mut file, &mut header).ok() != Some(64) {
        return false;
    }
    is_windows_exe(&header, |offset| {
        std::io::Seek::seek(&mut file, std::io::SeekFrom::Start(offset)).ok()?;
        let mut mark = [0; 4];
        (std::io::Read::read(&mut file, &mut mark).ok()? == 4).then_some(mark)
    })
}

async fn drain(mut reader: impl AsyncRead + Unpin) {
    let mut buffer = [0; 4096];
    loop {
        match reader.read(&mut buffer).await {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
    }
}

async fn curl(
    args: &[&str],
    seconds: u64,
    cancel: &mut watch::Receiver<bool>,
) -> Result<Vec<u8>, Issue> {
    let curl = resolve_executable_entry("curl".as_ref()).ok_or(Issue::UnsupportedInstallation)?;
    let mut command = Command::new(curl);
    command.args(args);
    command.env_remove("BASH_ENV").env_remove("ENV");
    crate::agent_update::run(command, seconds, cancel)
        .await
        .map_err(|issue| {
            if issue == Issue::UpdateFailed {
                Issue::CheckFailed
            } else {
                issue
            }
        })
}

/// Shared with the tests of the header fetch: `curl` arguments stay here.
async fn head(url: &str, cancel: &mut watch::Receiver<bool>) -> Result<String, Issue> {
    let bytes = curl(
        &[
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--head",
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
            url,
        ],
        35,
        cancel,
    )
    .await?;
    String::from_utf8(bytes).map_err(|_| Issue::InvalidReport)
}

async fn download(
    url: &str,
    dest: &Path,
    len: u64,
    cancel: &mut watch::Receiver<bool>,
) -> Result<(), Issue> {
    if *cancel.borrow() {
        return Err(Issue::Interrupted);
    }
    let curl = resolve_executable_entry("curl".as_ref()).ok_or(Issue::UnsupportedInstallation)?;
    let limit = len.to_string();
    let output = dest.to_string_lossy().into_owned();
    let mut command = Command::new(curl);
    command
        .args([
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
            "580",
            "--max-filesize",
            &limit,
            "--output",
            &output,
            url,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .env_remove("BASH_ENV")
        .env_remove("ENV")
        .kill_on_drop(true);
    let mut child =
        crate::process_tree::ProcessTree::spawn(&mut command).map_err(|_| Issue::UpdateFailed)?;
    let stderr = child.stderr().ok_or(Issue::UpdateFailed)?;
    let result = {
        let wait = async {
            let (_, status) = tokio::try_join!(
                async {
                    drain(stderr).await;
                    Ok::<(), std::io::Error>(())
                },
                child.wait()
            )
            .map_err(|_| Issue::UpdateFailed)?;
            if status.success() {
                Ok(())
            } else {
                Err(Issue::UpdateFailed)
            }
        };
        tokio::select! {
            result = tokio::time::timeout(Duration::from_secs(600), wait) => {
                result.unwrap_or(Err(Issue::TimedOut))
            }
            _ = cancel.changed() => Err(Issue::Interrupted),
        }
    };
    if result.is_err() {
        child.start_kill();
        let _ = child.wait().await;
        let _ = std::fs::remove_file(dest);
    }
    result
}

async fn resolve(
    version: &str,
    platform_name: &str,
    cancel: &mut watch::Receiver<bool>,
) -> Result<Artifact, Issue> {
    let file = artifact_file(version, platform_name)?;
    let mut last = Issue::CheckFailed;
    for base in [PRIMARY, FALLBACK] {
        let url = artifact_url(base, &file)?;
        match head(&url, cancel).await {
            Ok(text) => match (published_md5(&text), published_length(&text)) {
                (Ok(md5), Ok(len)) => return Ok(Artifact { url, md5, len }),
                (Err(issue), _) | (_, Err(issue)) => last = issue,
            },
            Err(issue) => last = issue,
        }
    }
    Err(last)
}

fn place(from: &Path, dest: &Path) -> Result<(), Issue> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|_| Issue::UpdateFailed)?;
    }
    let temporary = dest.with_extension("partial");
    std::fs::copy(from, &temporary).map_err(|_| Issue::UpdateFailed)?;
    if std::fs::rename(&temporary, dest).is_err() {
        let _ = std::fs::remove_file(&temporary);
        return Err(Issue::UpdateFailed);
    }
    Ok(())
}

fn write_config(grok_dir: &Path) -> Result<(), Issue> {
    let path = grok_dir.join("config.toml");
    let existing = if path.is_file() {
        Some(std::fs::read_to_string(&path).map_err(|_| Issue::UpdateFailed)?)
    } else {
        None
    };
    let text = with_internal_installer(existing.as_deref());
    crate::claude_settings::replace_file(&path, text.as_bytes()).map_err(|_| Issue::UpdateFailed)
}

pub(super) async fn review(
    entry: PathBuf,
    cancel: &mut watch::Receiver<bool>,
) -> Result<super::Fresh, Issue> {
    let missing = if has_command("curl") {
        Vec::new()
    } else {
        vec!["curl".to_owned()]
    };
    let platform_name = platform(std::env::consts::ARCH).ok_or(Issue::NotFound)?;
    let (version, artifact) = if missing.is_empty() {
        let version = super::pointed_version(&super::fetch(super::CHANNEL, "256", cancel).await?)?;
        let artifact = resolve(&version, platform_name, cancel).await?;
        (Some(version), Some(artifact))
    } else {
        (None, None)
    };
    Ok(super::Fresh {
        offer: AgentInstallationOffer {
            installer_url: artifact
                .as_ref()
                .map(|artifact| artifact.url.clone())
                .unwrap_or_else(|| INSTALLER_PAGE.to_owned()),
            installer_sha256: None,
            missing_prerequisites: missing,
            requires_node: false,
        },
        version,
        script: None,
        artifact_md5: artifact.as_ref().map(|artifact| artifact.md5.clone()),
        artifact_len: artifact.as_ref().map(|artifact| artifact.len),
        entry,
        checked: std::time::Instant::now(),
    })
}

pub(super) async fn install(
    fresh: &super::Fresh,
    state: &Mutex<super::super::State>,
    cancel: &mut watch::Receiver<bool>,
) -> Result<(), Issue> {
    let (Some(version), Some(md5), Some(len)) = (
        fresh.version.as_deref(),
        fresh.artifact_md5.as_deref(),
        fresh.artifact_len,
    ) else {
        return Err(Issue::UnsupportedInstallation);
    };
    if super::destination()? != fresh.entry || std::fs::symlink_metadata(&fresh.entry).is_ok() {
        return Err(Issue::StaleCheck);
    }
    if !has_command("curl") {
        return Err(Issue::UnsupportedInstallation);
    }
    let platform_name = platform(std::env::consts::ARCH).ok_or(Issue::UnsupportedInstallation)?;
    let now = super::pointed_version(&super::fetch(super::CHANNEL, "256", cancel).await?)?;
    if now != version {
        return Err(Issue::StaleCheck);
    }
    let artifact = resolve(&now, platform_name, cancel).await?;
    if artifact.md5 != md5 || artifact.len != len {
        return Err(Issue::StaleCheck);
    }
    let grok_dir = fresh
        .entry
        .parent()
        .and_then(Path::parent)
        .ok_or(Issue::UnsupportedInstallation)?;
    let downloads = grok_dir.join("downloads");
    std::fs::create_dir_all(&downloads).map_err(|_| Issue::UpdateFailed)?;
    let file = downloads.join(artifact_file(version, platform_name)?);
    {
        let mut state = state.lock().await;
        state.snapshot.installation_attempted = true;
        state.snapshot.phase = synchord_protocol::AgentUpdatePhase::Installing;
    }
    download(&artifact.url, &file, len, cancel).await?;
    let size = std::fs::metadata(&file).map(|data| data.len()).unwrap_or(0);
    if size != len || md5_file(&file)? != md5 || !exe_header_ok(&file) {
        let _ = std::fs::remove_file(&file);
        return Err(Issue::VerificationFailed);
    }
    let agent = fresh.entry.with_file_name("agent.exe");
    if let Err(error) = place(&file, &fresh.entry) {
        let _ = std::fs::remove_file(&file);
        return Err(error);
    }
    if let Err(error) = place(&file, &agent) {
        let _ = std::fs::remove_file(&fresh.entry);
        let _ = std::fs::remove_file(&file);
        return Err(error);
    }
    if let Err(error) = write_config(grok_dir) {
        let _ = std::fs::remove_file(&fresh.entry);
        let _ = std::fs::remove_file(&agent);
        return Err(error);
    }
    state.lock().await.snapshot.phase = synchord_protocol::AgentUpdatePhase::Verifying;
    super::super::verify_version(&fresh.entry, version, cancel).await
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
HTTP/2 302 \r\n\
content-length: 0\r\n\
\r\n\
HTTP/2 200 \r\n\
content-type: application/octet-stream\r\n\
content-length: 172906128\r\n\
etag: \"d0c749e546258ba7a6f1ebab262b94da\"\r\n\
x-goog-hash: crc32c=4VG6qQ==\r\n\
x-goog-hash: md5=0MdJ5UYli6em8eurJiuU2g==\r\n";

    #[test]
    fn md5_matches_the_published_vectors() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"a"), "0cc175b9c0f1b6a831c399e269772661");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            md5_hex(b"message digest"),
            "f96b697d7cb7938d525a2f31aaf161d0"
        );
        let long =
            b"12345678901234567890123456789012345678901234567890123456789012345678901234567890";
        assert_eq!(md5_hex(long), "57edf4a22be3c955ac49da2e2107b67a");
    }

    #[test]
    fn the_object_store_md5_is_taken_only_when_the_two_headers_agree() {
        assert_eq!(
            published_md5(SAMPLE).unwrap(),
            "d0c749e546258ba7a6f1ebab262b94da"
        );
        assert_eq!(published_length(SAMPLE).unwrap(), 172_906_128);
        let etag_only =
            "HTTP/2 200 \r\netag: \"d41d8cd98f00b204e9800998ecf8427e\"\r\ncontent-length: 4\r\n";
        assert_eq!(
            published_md5(etag_only).unwrap(),
            "d41d8cd98f00b204e9800998ecf8427e"
        );
        let goog_only =
            "HTTP/2 200 \r\nx-goog-hash: md5=1B2M2Y8AsgTpgAmY7PhCfg==\r\ncontent-length: 4\r\n";
        assert_eq!(
            published_md5(goog_only).unwrap(),
            "d41d8cd98f00b204e9800998ecf8427e"
        );
        let disagree = SAMPLE.replace("0MdJ5UYli6em8eurJiuU2g==", "1B2M2Y8AsgTpgAmY7PhCfg==");
        assert_eq!(published_md5(&disagree), Err(Issue::InvalidReport));
        let weak =
            "HTTP/2 200 \r\netag: W/\"d41d8cd98f00b204e9800998ecf8427e\"\r\ncontent-length: 4\r\n";
        assert_eq!(published_md5(weak), Err(Issue::InvalidReport));
        assert_eq!(
            published_length("HTTP/2 200 \r\ncontent-length: 0\r\n"),
            Err(Issue::InvalidReport)
        );
        assert_eq!(published_md5("HTTP/2 404 \r\n"), Err(Issue::InvalidReport));
    }

    #[test]
    fn the_artifact_name_is_the_stable_windows_exe() {
        assert_eq!(platform("x86_64"), Some("windows-x86_64"));
        assert_eq!(platform("x86"), Some("windows-x86_64"));
        assert_eq!(platform("aarch64"), Some("windows-aarch64"));
        assert_eq!(platform("arm"), None);
        assert_eq!(
            artifact_file("1.0.70", "windows-x86_64").unwrap(),
            "grok-1.0.70-windows-x86_64.exe"
        );
        assert!(artifact_file("1.0.70;rm", "windows-x86_64").is_err());
        assert!(artifact_file("1.0.70", "windows-x86_64/../x").is_err());
        assert_eq!(
            artifact_url(PRIMARY, "grok-1.0.70-windows-x86_64.exe").unwrap(),
            "https://x.ai/cli/grok-1.0.70-windows-x86_64.exe"
        );
        assert!(artifact_url("https://example.invalid", "grok-1.0.70-windows-x86_64.exe").is_err());
    }

    #[test]
    fn the_program_lands_under_the_profile_grok_bin() {
        let home = std::env::temp_dir().join("someone");
        let entry = entry_for(&home, "x86_64", false).unwrap();
        assert_eq!(entry, home.join(".grok").join("bin").join("grok.exe"));
        assert!(entry_for(&home, "x86_64", true).is_err());
        assert!(entry_for(&home, "arm", false).is_err());
        assert!(entry_for(Path::new("relative"), "x86_64", false).is_err());
    }

    #[test]
    fn stable_install_marks_the_cli_section_and_leaves_the_rest() {
        assert_eq!(
            with_internal_installer(None),
            "[cli]\r\ninstaller = \"internal\"\r\n"
        );
        assert_eq!(
            with_internal_installer(Some("[cli]\r\nchannel = \"alpha\"\r\nmodel = \"x\"\r\n")),
            "[cli]\r\ninstaller = \"internal\"\r\nmodel = \"x\"\r\n"
        );
        assert_eq!(
            with_internal_installer(Some("[ui]\r\ninstaller = \"leave\"\r\n")),
            "[ui]\r\ninstaller = \"leave\"\r\n[cli]\r\ninstaller = \"internal\"\r\n"
        );
    }

    #[test]
    fn a_pe_header_is_required() {
        let mut header = [0u8; 64];
        header[0] = b'M';
        header[1] = b'Z';
        header[0x3c] = 64;
        assert!(is_windows_exe(&header, |_| Some(*b"PE\0\0")));
        assert!(!is_windows_exe(&header, |_| Some(*b"nope")));
        header[0] = b'E';
        assert!(!is_windows_exe(&header, |_| Some(*b"PE\0\0")));
    }
}
