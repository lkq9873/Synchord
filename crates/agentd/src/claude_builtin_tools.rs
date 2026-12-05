//! Claude Code's built-in tools, as its installed version reports them.
//!
//! `--tools` and `--disallowedTools` take these names, and a name the version
//! does not know is dropped without a word. The desktop's tool limits used to
//! carry a list measured on one version (2.1.329), so a tool a later version
//! added was missing from every conversation whose tools had been limited.
//!
//! The list is what `system/init` reports when the CLI starts with
//! Synchord's tool flags (`--permission-prompt-tool stdio`, `--tools
//! default`): `AskUserQuestion`, `EnterPlanMode` and `ExitPlanMode` are there
//! only with the first of them. The CLI is started once per installed
//! version, from discovery and never on the way to a conversation, in a
//! folder of its own: a scratch configuration folder and home, no MCP
//! servers, and the Messages API pointed at a loopback port that accepts and
//! never answers. `system/init` comes before the first request is answered
//! (about 0.4 s on 2.1.329), and the CLI is stopped as soon as it has. No
//! account, credential or network is used. The answer is kept beside the
//! service's state under the Claude Code and service versions, so a new
//! version of either measures again.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use synchord_protocol::AgentBuiltinTools;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

use crate::process_tree::ProcessTree;

const FILE: &str = "claude-builtin-tools.json";
/// A list is a few dozen names. A file far past that is not one.
const MAX_BYTES: u64 = 256 * 1024;
/// How long the CLI may take to report `system/init`. Discovery answers
/// within 20 seconds and reads the version first.
const INIT_TIMEOUT: Duration = Duration::from_secs(10);
/// A failed measurement is tried again after this long, not on every
/// discovery: a CLI that never reports would cost each discovery the timeout.
const RETRY_AFTER: Duration = Duration::from_secs(10 * 60);

/// One measurement at a time: discoveries that overlap find the first one's
/// answer kept instead of starting the CLI again.
static MEASURING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// Versions whose measurement failed in this run of the service, with why.
static FAILED: std::sync::Mutex<Vec<(String, Instant, String)>> = std::sync::Mutex::new(Vec::new());

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Kept {
    /// The service whose launch flags the list was measured under.
    agentd_version: String,
    /// `claude --version`, as discovery reads it.
    claude_version: String,
    tools: Vec<String>,
}

/// The built-in tools of the Claude Code at `path`, whose `--version` read
/// `version`: kept, or measured now when this version has none kept.
pub(crate) async fn for_version(path: &Path, version: Option<&str>) -> AgentBuiltinTools {
    let root = crate::persistence::state_directory();
    for_version_in(root.as_deref(), path, version).await
}

async fn for_version_in(
    root: Option<&Path>,
    path: &Path,
    version: Option<&str>,
) -> AgentBuiltinTools {
    let Some(version) = version else {
        return unavailable(
            None,
            "Claude Code did not report its version, so its built-in tools were not measured"
                .to_owned(),
        );
    };
    let _measuring = MEASURING.lock().await;
    if let Some(tools) = root.and_then(|root| load(root, version)) {
        return measured(version, tools);
    }
    if let Some(reason) = recent_failure(version) {
        return unavailable(Some(version), reason);
    }
    match measure(path).await {
        Ok(tools) => {
            if let Some(root) = root {
                save(root, version, &tools);
            }
            measured(version, tools)
        }
        Err(reason) => {
            // `2.1.329 (Claude Code)` reads as `Claude Code 2.1.329`.
            let number = version.split_whitespace().next().unwrap_or(version);
            let reason =
                format!("Claude Code {number} did not report its built-in tools: {reason}");
            remember_failure(version, &reason);
            unavailable(Some(version), reason)
        }
    }
}

fn measured(version: &str, tools: Vec<String>) -> AgentBuiltinTools {
    AgentBuiltinTools {
        version: Some(version.to_owned()),
        tools,
        unavailable: None,
    }
}

fn unavailable(version: Option<&str>, reason: String) -> AgentBuiltinTools {
    AgentBuiltinTools {
        version: version.map(str::to_owned),
        tools: Vec::new(),
        unavailable: Some(reason),
    }
}

fn recent_failure(version: &str) -> Option<String> {
    let failed = FAILED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    failed
        .iter()
        .find(|(failed, at, _)| failed == version && at.elapsed() < RETRY_AFTER)
        .map(|(_, _, reason)| reason.clone())
}

fn remember_failure(version: &str, reason: &str) {
    let mut failed = FAILED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    failed.retain(|(failed, _, _)| failed != version);
    failed.push((version.to_owned(), Instant::now(), reason.to_owned()));
}

fn load(root: &Path, claude_version: &str) -> Option<Vec<String>> {
    let path = root.join(FILE);
    if std::fs::metadata(&path).ok()?.len() > MAX_BYTES {
        return None;
    }
    let kept: Kept = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    (kept.agentd_version == env!("CARGO_PKG_VERSION")
        && kept.claude_version == claude_version
        && !kept.tools.is_empty())
    .then_some(kept.tools)
}

/// Keep this version's list in place of the last one. A failure costs only
/// a measurement at the next start.
fn save(root: &Path, claude_version: &str, tools: &[String]) {
    let kept = Kept {
        agentd_version: env!("CARGO_PKG_VERSION").to_owned(),
        claude_version: claude_version.to_owned(),
        tools: tools.to_vec(),
    };
    let written = serde_json::to_vec(&kept)
        .map_err(std::io::Error::other)
        .and_then(|bytes| crate::persistence::write_atomically(root, FILE, &bytes));
    if let Err(error) = written {
        eprintln!("agentd: could not keep Claude Code's built-in tools: {error}");
    }
}

/// The names `system/init` lists, MCP tools left out, in its order.
fn builtin_names(init: &Value) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for name in init
        .get("tools")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if !name.is_empty() && !name.starts_with("mcp__") && !names.iter().any(|seen| seen == name)
        {
            names.push(name.to_owned());
        }
    }
    names
}

/// A scratch folder of the measurement's own, removed with it.
struct Scratch(PathBuf);

const SCRATCH_PREFIX: &str = "synchord-claude-tools-";
/// A measurement lasts seconds; a scratch folder this old was left by a
/// service stopped in the middle of one, whose `Drop` never ran.
const ABANDONED_AFTER: Duration = Duration::from_secs(60 * 60);

impl Scratch {
    fn new() -> std::io::Result<Self> {
        let temp = std::env::temp_dir();
        remove_abandoned(&temp);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let root = temp.join(format!("{SCRATCH_PREFIX}{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(root.join("home").join(".claude"))?;
        std::fs::create_dir_all(root.join("workspace"))?;
        Ok(Self(root))
    }
}

fn remove_abandoned(temp: &Path) {
    let Ok(entries) = std::fs::read_dir(temp) else {
        return;
    };
    for entry in entries.flatten() {
        let abandoned = entry
            .file_name()
            .to_string_lossy()
            .starts_with(SCRATCH_PREFIX)
            && entry.file_type().is_ok_and(|kind| kind.is_dir())
            && entry
                .metadata()
                .and_then(|meta| meta.modified())
                .is_ok_and(|at| at.elapsed().is_ok_and(|age| age > ABANDONED_AFTER));
        if abandoned {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The variables that would point the CLI at an account, a provider or the
/// person's own configuration.
fn withheld(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    name.starts_with("ANTHROPIC_")
        || name.starts_with("CLAUDE_CODE_USE_")
        || name == "CLAUDE_CODE_OAUTH_TOKEN"
        || name == "CLAUDE_CONFIG_DIR"
}

async fn measure(path: &Path) -> Result<Vec<String>, String> {
    let scratch = Scratch::new().map_err(|error| format!("no scratch folder ({error})"))?;
    // Accepts connections and answers none: whatever the CLI asks the
    // Messages API waits here until the CLI is stopped.
    let loopback = std::net::TcpListener::bind(("127.0.0.1", 0))
        .and_then(|listener| listener.local_addr().map(|address| (listener, address)))
        .map_err(|error| format!("no loopback port ({error})"))?;
    let home = scratch.0.join("home");
    let mut command = Command::new(path);
    for (name, _) in std::env::vars_os() {
        if withheld(&name.to_string_lossy()) {
            command.env_remove(&name);
        }
    }
    command
        .args([
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--permission-mode",
            "default",
            "--permission-prompt-tool",
            "stdio",
            "--tools",
            "default",
            "--strict-mcp-config",
            "--mcp-config",
            r#"{"mcpServers":{}}"#,
        ])
        .current_dir(scratch.0.join("workspace"))
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("CLAUDE_CONFIG_DIR", home.join(".claude"))
        .env("ANTHROPIC_BASE_URL", format!("http://{}", loopback.1))
        .env("ANTHROPIC_API_KEY", "synchord-tool-listing-not-a-key")
        .env("DISABLE_AUTOUPDATER", "1")
        .env("DISABLE_TELEMETRY", "1")
        .env("DISABLE_ERROR_REPORTING", "1")
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child =
        ProcessTree::spawn(&mut command).map_err(|error| format!("it did not start ({error})"))?;
    let result = read_init(&mut child).await;
    child.start_kill();
    let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
    drop(child);
    drop(loopback);
    drop(scratch);
    result
}

async fn read_init(child: &mut ProcessTree) -> Result<Vec<String>, String> {
    let (Some(mut stdin), Some(stdout)) = (child.stdin(), child.stdout()) else {
        return Err("it gave no pipes".to_owned());
    };
    // `system/init` comes with the first message, not before it.
    let message = json!({
        "type": "user",
        "message": {"role": "user", "content": "hi"},
        "parent_tool_use_id": null,
        "session_id": "",
    });
    stdin
        .write_all(format!("{message}\n").as_bytes())
        .await
        .map_err(|error| format!("it took no message ({error})"))?;
    let _ = stdin.flush().await;
    // The CLI reports `system/init` before the turn's `result`; a turn that
    // ends without one will not report it.
    let reading = async {
        let mut lines = BufReader::new(stdout).lines();
        while let Some(line) = lines.next_line().await.ok().flatten() {
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            match value.get("type").and_then(Value::as_str) {
                Some("system") if value.get("subtype").and_then(Value::as_str) == Some("init") => {
                    return Ok(value);
                }
                Some("result") => return Err("its turn ended without a system/init".to_owned()),
                _ => {}
            }
        }
        Err("it exited without a system/init".to_owned())
    };
    let init = tokio::time::timeout(INIT_TIMEOUT, reading)
        .await
        .map_err(|_| format!("no system/init within {} seconds", INIT_TIMEOUT.as_secs()))??;
    drop(stdin);
    let names = builtin_names(&init);
    if names.is_empty() {
        return Err("its system/init listed none".to_owned());
    }
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_tools_and_repeats_are_left_out_in_the_reported_order() {
        let init = json!({"type": "system", "subtype": "init",
            "tools": ["Task", "Bash", "mcp__probe__probe_tool", "Read", "Bash", "", 7]});
        assert_eq!(builtin_names(&init), ["Task", "Bash", "Read"]);
        assert!(builtin_names(&json!({"type": "system"})).is_empty());
    }

    #[test]
    fn a_kept_list_is_read_back_only_for_the_versions_that_measured_it() {
        let root = tempfile::tempdir().unwrap();
        assert!(
            load(root.path(), "2.1.329 (Claude Code)").is_none(),
            "nothing kept yet"
        );
        save(
            root.path(),
            "2.1.329 (Claude Code)",
            &["Read".to_owned(), "Bash".to_owned()],
        );
        assert_eq!(
            load(root.path(), "2.1.329 (Claude Code)").unwrap(),
            ["Read", "Bash"]
        );
        assert!(
            load(root.path(), "2.1.330 (Claude Code)").is_none(),
            "another Claude Code version"
        );
        let other_service = json!({"agentdVersion": "0.0.0-other", "claudeVersion": "2.1.329 (Claude Code)", "tools": ["Read"]});
        std::fs::write(root.path().join(FILE), other_service.to_string()).unwrap();
        assert!(
            load(root.path(), "2.1.329 (Claude Code)").is_none(),
            "another service's launch flags"
        );
        std::fs::write(root.path().join(FILE), vec![b' '; MAX_BYTES as usize + 1]).unwrap();
        assert!(
            load(root.path(), "2.1.329 (Claude Code)").is_none(),
            "oversized"
        );
    }

    // Opening a folder to date it is a Unix call.
    #[cfg(unix)]
    #[test]
    fn only_scratch_folders_left_long_ago_are_removed() {
        let temp = tempfile::tempdir().unwrap();
        let old = temp.path().join(format!("{SCRATCH_PREFIX}1-1"));
        let fresh = temp.path().join(format!("{SCRATCH_PREFIX}2-2"));
        let stranger = temp.path().join("someone-elses");
        for dir in [&old, &fresh, &stranger] {
            std::fs::create_dir_all(dir.join("home")).unwrap();
        }
        let long_ago = std::time::SystemTime::now() - ABANDONED_AFTER - Duration::from_secs(60);
        for dir in [&old, &stranger] {
            std::fs::File::open(dir)
                .unwrap()
                .set_modified(long_ago)
                .unwrap();
        }
        remove_abandoned(temp.path());
        assert!(!old.exists(), "left by a stopped service");
        assert!(
            fresh.exists(),
            "maybe another service's measurement under way"
        );
        assert!(stranger.exists(), "not ours");
    }

    #[test]
    fn what_would_reach_an_account_is_withheld() {
        for name in [
            "ANTHROPIC_API_KEY",
            "anthropic_base_url",
            "ANTHROPIC_AUTH_TOKEN",
            "CLAUDE_CODE_USE_BEDROCK",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "CLAUDE_CONFIG_DIR",
        ] {
            assert!(withheld(name), "{name}");
        }
        for name in ["PATH", "CLAUDE_CODE_GIT_BASH_PATH", "HOME"] {
            assert!(!withheld(name), "{name}");
        }
    }

    /// A stand-in CLI: it records its arguments and the variables that
    /// matter, counts its runs, waits for the first message, then reports
    /// `system/init` (or, as `quiet`, ends the turn and stays without one).
    #[cfg(unix)]
    fn stand_in(dir: &Path, quiet: bool) -> PathBuf {
        let cli = dir.join("claude");
        let report = if quiet {
            "echo '{\"type\":\"result\",\"subtype\":\"success\"}'\nsleep 30".to_owned()
        } else {
            r#"echo '{"type":"command_lifecycle"}'
echo 'not json'
echo '{"type":"system","subtype":"init","tools":["Task","AskUserQuestion","Bash","mcp__x__y","Read"]}'
sleep 30"#
                .to_owned()
        };
        crate::process_tree::testing::executable(
            &cli,
            &format!(
                r#"#!/bin/sh
here=$(dirname "$0")
echo run >> "$here/runs"
printf '%s\n' "$@" > "$here/args"
{{ echo "config=$CLAUDE_CONFIG_DIR"; echo "base=$ANTHROPIC_BASE_URL"; echo "key=$ANTHROPIC_API_KEY"; }} > "$here/env"
read line
echo "$line" > "$here/message"
{report}
"#
            ),
        );
        cli
    }

    /// The installed CLI named by `SYNCHORD_REAL_CLAUDE`, measured as
    /// discovery measures it: scratch home, loopback port, no account.
    /// `SYNCHORD_REAL_CLAUDE=$(readlink -f $(which claude)) cargo test -p
    /// agentd --bin agentd real_claude_code -- --ignored --nocapture`
    #[tokio::test]
    #[ignore = "starts the installed Claude Code"]
    async fn real_claude_code_reports_its_builtin_tools() {
        let cli = std::env::var_os("SYNCHORD_REAL_CLAUDE").expect("SYNCHORD_REAL_CLAUDE");
        let started = Instant::now();
        let tools = measure(Path::new(&cli)).await.unwrap();
        println!(
            "{} tools in {:?}: {}",
            tools.len(),
            started.elapsed(),
            tools.join(",")
        );
        for expected in ["Read", "Bash", "AskUserQuestion", "ExitPlanMode"] {
            assert!(
                tools.iter().any(|tool| tool == expected),
                "{expected} in {tools:?}"
            );
        }
        assert!(tools.iter().all(|tool| !tool.starts_with("mcp__")));
    }

    #[cfg(unix)]
    fn runs(dir: &Path) -> usize {
        std::fs::read_to_string(dir.join("runs"))
            .unwrap_or_default()
            .lines()
            .count()
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn measured_once_per_version_from_an_isolated_start_with_synchords_tool_flags() {
        let cli_dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let cli = stand_in(cli_dir.path(), false);
        let started = Instant::now();
        let first = for_version_in(Some(state.path()), &cli, Some("9.0.1 (Claude Code)")).await;
        assert!(
            started.elapsed() < Duration::from_secs(8),
            "stopped once it reported, not left to run"
        );
        assert_eq!(
            first,
            measured(
                "9.0.1 (Claude Code)",
                vec![
                    "Task".into(),
                    "AskUserQuestion".into(),
                    "Bash".into(),
                    "Read".into()
                ]
            )
        );
        let args = std::fs::read_to_string(cli_dir.path().join("args")).unwrap();
        let args: Vec<&str> = args.lines().collect();
        for pair in [
            ["--permission-prompt-tool", "stdio"],
            ["--tools", "default"],
            ["--input-format", "stream-json"],
        ] {
            assert!(
                args.windows(2).any(|window| window == pair),
                "{pair:?} in {args:?}"
            );
        }
        assert!(args.contains(&"--strict-mcp-config"));
        let env = std::fs::read_to_string(cli_dir.path().join("env")).unwrap();
        let config = env
            .lines()
            .find_map(|line| line.strip_prefix("config="))
            .unwrap();
        assert!(
            config.contains("synchord-claude-tools-"),
            "a scratch configuration folder: {config}"
        );
        assert!(!Path::new(config).exists(), "removed afterwards");
        assert!(env.contains("base=http://127.0.0.1:"), "{env}");
        assert!(env.contains("key=synchord-tool-listing-not-a-key"), "{env}");
        let message: Value =
            serde_json::from_str(&std::fs::read_to_string(cli_dir.path().join("message")).unwrap())
                .unwrap();
        assert_eq!(message["type"], "user");

        let again = for_version_in(Some(state.path()), &cli, Some("9.0.1 (Claude Code)")).await;
        assert_eq!(again, first);
        assert_eq!(runs(cli_dir.path()), 1, "kept, not measured again");
        let updated = for_version_in(Some(state.path()), &cli, Some("9.0.2 (Claude Code)")).await;
        assert_eq!(updated.version.as_deref(), Some("9.0.2 (Claude Code)"));
        assert_eq!(runs(cli_dir.path()), 2, "a new version is measured");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_cli_that_reports_nothing_is_said_so_and_not_kept() {
        let cli_dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let cli = stand_in(cli_dir.path(), true);
        let started = Instant::now();
        let answer = for_version_in(Some(state.path()), &cli, Some("9.0.3 (Claude Code)")).await;
        assert!(
            started.elapsed() < Duration::from_secs(8),
            "the turn's end is the answer, not the timeout"
        );
        assert!(answer.tools.is_empty());
        assert_eq!(
            answer.unavailable.as_deref(),
            Some(
                "Claude Code 9.0.3 did not report its built-in tools: its turn ended without a system/init"
            )
        );
        assert!(!state.path().join(FILE).exists(), "nothing kept");
        let again = for_version_in(Some(state.path()), &cli, Some("9.0.3 (Claude Code)")).await;
        assert_eq!(again, answer);
        assert_eq!(
            runs(cli_dir.path()),
            1,
            "not started again on the next discovery"
        );

        let unknown = for_version_in(Some(state.path()), &cli, None).await;
        assert!(unknown.version.is_none() && unknown.tools.is_empty());
        assert!(
            unknown
                .unavailable
                .unwrap()
                .contains("did not report its version")
        );
        assert_eq!(runs(cli_dir.path()), 1);
    }
}
