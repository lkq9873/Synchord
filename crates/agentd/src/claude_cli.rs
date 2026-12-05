//! Bounded, local Claude Code configuration commands.

use std::{path::Path, process::Stdio, time::Duration};

use synchord_protocol::AgentKind;
use tokio::{process::Command, time::timeout};

pub(crate) async fn run(dir: &Path, args: &[&str]) -> Result<String, String> {
    output(dir, args, Duration::from_secs(30))
        .await
        .map(|result| result.text)
}

pub(crate) struct LocalOutput {
    pub(crate) text: String,
    pub(crate) warning: Option<String>,
}

pub(crate) async fn output(
    dir: &Path,
    args: &[&str],
    limit: Duration,
) -> Result<LocalOutput, String> {
    let entry = crate::agent_registry::launch_for(AgentKind::Claude);
    let mut command = Command::new(entry.command);
    command
        .args(args)
        .current_dir(dir)
        .env("DISABLE_AUTOUPDATER", "1")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = timeout(limit, crate::process_tree::output(&mut command))
        .await
        .map_err(|_| "The Claude Code command took too long.")?
        .map_err(|error| format!("Could not run Claude Code: {error}"))?;
    if !output.status.success() {
        let mut reason = String::from_utf8_lossy(&output.stderr);
        if reason.trim().is_empty() {
            reason = String::from_utf8_lossy(&output.stdout);
        }
        let reason: String = reason.trim().chars().take(4000).collect();
        return Err(format!("Claude Code failed ({}): {reason}", output.status));
    }
    let text =
        String::from_utf8(output.stdout).map_err(|_| "Claude Code returned non-UTF-8 output.")?;
    let warning = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    Ok(LocalOutput {
        text,
        warning: (!warning.is_empty()).then_some(warning),
    })
}

/// Keep the confirmation tied to the displayed text and the selected target.
pub(crate) fn fingerprint(parts: &[&str]) -> String {
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    for part in parts {
        hash.update(&(part.len() as u64).to_le_bytes());
        hash.update(part.as_bytes());
    }
    use std::fmt::Write;
    let mut result = String::with_capacity(64);
    for byte in hash.finish().as_ref() {
        let _ = write!(result, "{byte:02x}");
    }
    result
}
