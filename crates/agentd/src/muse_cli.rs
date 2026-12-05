//! Non-generating Muse CLI helpers used by the MSP session and account checks.
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use synchord_protocol::{AgentPath, SessionId};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

const MUSE_SKILLS_TIMEOUT: Duration = Duration::from_secs(10);
const MUSE_USAGE_TIMEOUT: Duration = Duration::from_secs(20);
const MUSE_SKILLS_STDOUT_LIMIT: usize = 1024 * 1024;
const MUSE_SKILLS_STDERR_LIMIT: usize = 8 * 1024;
const MUSE_SKILLS_LIMIT: usize = 64;

async fn drain_bounded<R>(mut reader: R, limit: usize) -> std::io::Result<(Vec<u8>, bool)>
where
    R: AsyncRead + Unpin,
{
    let mut retained = Vec::with_capacity(limit.min(8 * 1024));
    let mut buffer = [0_u8; 8 * 1024];
    let mut truncated = false;
    loop {
        let read = reader.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        let remaining = limit.saturating_sub(retained.len());
        let keep = remaining.min(read);
        retained.extend_from_slice(&buffer[..keep]);
        truncated |= keep < read;
    }
    Ok((retained, truncated))
}

fn format_muse_skills(value: &Value) -> Result<String, String> {
    let skills = value
        .get("skills")
        .and_then(Value::as_array)
        .ok_or_else(|| "Muse skills response omitted the skills array".to_owned())?;
    if skills.len() > MUSE_SKILLS_LIMIT {
        return Err(format!(
            "Muse returned {} enabled skills; the Synchord limit is {MUSE_SKILLS_LIMIT}",
            skills.len()
        ));
    }
    let diagnostic_count = value
        .get("diagnostics")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    let mut output = format!("### Muse Code enabled skills\n\n{} skill", skills.len());
    if skills.len() != 1 {
        output.push('s');
    }
    if diagnostic_count > 0 {
        output.push_str(&format!(" · {diagnostic_count} diagnostic"));
        if diagnostic_count != 1 {
            output.push('s');
        }
    }
    output.push_str("\n\n");
    if skills.is_empty() {
        output.push_str("No enabled skills were reported for this workspace.");
        return Ok(output);
    }

    for skill in skills {
        let id = bounded_inline(skill.get("id"), "unknown", 128);
        let name = bounded_inline(
            skill.get("display_name").or_else(|| skill.get("name")),
            &id,
            128,
        );
        let scope = bounded_inline(skill.get("scope"), "unknown scope", 64);
        let activation = bounded_inline(skill.get("activation"), "unknown", 32);
        let startup_tokens = skill
            .pointer("/context_cost/startup_estimated_tokens")
            .and_then(Value::as_u64);
        output.push_str(&format!(
            "- **{}** (`{}`) · {} · {}",
            escape_markdown(&name),
            escape_code(&id),
            escape_markdown(&scope),
            escape_markdown(&activation)
        ));
        if let Some(tokens) = startup_tokens {
            output.push_str(&format!(" · ~{tokens} startup tokens"));
        }
        output.push('\n');
        let description = bounded_inline(skill.get("description"), "No description.", 384);
        output.push_str(&format!("  {}\n", escape_markdown(&description)));
    }
    Ok(output.trim_end().to_owned())
}

fn bounded_inline(value: Option<&Value>, fallback: &str, limit: usize) -> String {
    let value = value.and_then(Value::as_str).unwrap_or(fallback);
    let collapsed = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= limit {
        return collapsed;
    }
    let mut bounded = collapsed
        .chars()
        .take(limit.saturating_sub(1))
        .collect::<String>();
    bounded.push('…');
    bounded
}

fn escape_markdown(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        if matches!(
            character,
            '\\' | '`' | '*' | '_' | '[' | ']' | '(' | ')' | '<' | '>' | '!' | '~' | '|'
        ) {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}

fn escape_code(value: &str) -> String {
    value.replace('`', "ˋ")
}

/// `muse skills`' and `muse serve`'s flag for reading what a workspace
/// configures for Muse Code, its own skills among it.
pub(crate) const TRUST_WORKSPACE: &str = "--trust-workspace";

/// The enabled-skill list for a workspace, read from Muse's own JSON command.
///
/// A free function rather than a method: it needs the executable, the workspace
/// and nothing else, and both Muse transports have to answer `/skills`. Leaving
/// it on the exec session made MSP silently drop the command, which is how a
/// transport switch quietly costs the user features.
///
/// `trusted` is the conversation's own posture: Muse Code skips a workspace's
/// own skills where it does not trust the workspace (1.4.2), and a full
/// access conversation's host was started trusting it.
pub(crate) async fn read_skills(
    command: &std::ffi::OsStr,
    workspace: &AgentPath,
    trusted: bool,
) -> Result<String, String> {
    let mut list = Command::new(command);
    list.env("MUSE_NO_AUTO_UPDATE", "1")
        .args([
            "skills",
            "list",
            "--source",
            "all",
            "--enabled-only",
            "--workspace",
        ])
        .arg(workspace.as_str());
    if trusted {
        list.arg(TRUST_WORKSPACE);
    }
    let mut child = crate::process_tree::spawn_child(
        list.arg("--json")
            .current_dir(workspace.as_str())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true),
    )
    .map_err(|error| format!("failed to launch `muse skills list`: {error}"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Muse skills stdout was unavailable".to_owned())?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "Muse skills stderr was unavailable".to_owned())?;
    let completed = tokio::time::timeout(MUSE_SKILLS_TIMEOUT, async {
        let stdout = drain_bounded(stdout, MUSE_SKILLS_STDOUT_LIMIT);
        let stderr = drain_bounded(stderr, MUSE_SKILLS_STDERR_LIMIT);
        let status = child.wait();
        tokio::try_join!(stdout, stderr, status)
    })
    .await;
    let ((stdout, stdout_truncated), (stderr, _), status) = match completed {
        Ok(Ok(completed)) => completed,
        Ok(Err(error)) => return Err(format!("Muse skills process failed: {error}")),
        Err(_) => {
            let _ = child.kill().await;
            return Err("Muse skills query timed out after 10 seconds".to_owned());
        }
    };
    if stdout_truncated {
        return Err("Muse skills output exceeded the 1 MiB limit".to_owned());
    }
    if !status.success() {
        return Err(String::from_utf8_lossy(&stderr).trim().to_owned());
    }
    let value: Value = serde_json::from_slice(&stdout)
        .map_err(|error| format!("Muse skills output was not valid JSON: {error}"))?;
    format_muse_skills(&value)
}

/// `muse init`: write the workspace's AGENTS.md from what Muse detects there,
/// with no model call (Muse 1.3.0, measured offline 2026-09-24). It never
/// replaces an existing file unless `--force` is asked for, and `--dry-run`
/// prints what it would write. Muse's own words come back as the answer.
pub(crate) async fn run_init(
    command: &std::ffi::OsStr,
    workspace: &AgentPath,
    dry_run: bool,
    force: bool,
) -> Result<String, String> {
    let mut init = Command::new(command);
    init.env("MUSE_NO_AUTO_UPDATE", "1").arg("init");
    if dry_run {
        init.arg("--dry-run");
    }
    if force {
        init.arg("--force");
    }
    let mut child = crate::process_tree::spawn_child(
        init.current_dir(workspace.as_str())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true),
    )
    .map_err(|error| format!("failed to launch `muse init`: {error}"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Muse init stdout was unavailable".to_owned())?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "Muse init stderr was unavailable".to_owned())?;
    let completed = tokio::time::timeout(MUSE_SKILLS_TIMEOUT, async {
        let stdout = drain_bounded(stdout, MUSE_SKILLS_STDOUT_LIMIT);
        let stderr = drain_bounded(stderr, MUSE_SKILLS_STDERR_LIMIT);
        let status = child.wait();
        tokio::try_join!(stdout, stderr, status)
    })
    .await;
    let ((stdout, _), (stderr, _), status) = match completed {
        Ok(Ok(completed)) => completed,
        Ok(Err(error)) => return Err(format!("Muse init process failed: {error}")),
        Err(_) => {
            let _ = child.kill().await;
            return Err("Muse init timed out after 10 seconds".to_owned());
        }
    };
    let said = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_owned();
    if status.success() {
        Ok([said(&stdout), said(&stderr)]
            .into_iter()
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n"))
    } else {
        Err(said(&stderr))
    }
}

/// Session token usage and estimated cost, from Muse's public export schema.
///
/// Free for the same reason as `read_skills`: the export is written by Muse for
/// a session id, and which protocol Synchord is talking is irrelevant to it.
pub(crate) async fn read_usage(
    command: &std::ffi::OsStr,
    workspace: &AgentPath,
    session_id: &str,
) -> Result<String, String> {
    let export_dir = std::env::temp_dir().join(format!("synchord-muse-usage-{}", SessionId::new()));
    create_private_directory(&export_dir)
        .map_err(|error| format!("failed to create private Muse export directory: {error}"))?;
    let export_path = export_dir.join("session.json");
    let mut command = Command::new(command);
    command
        .env("MUSE_NO_AUTO_UPDATE", "1")
        .args(["export", "--session"])
        .arg(session_id)
        .arg("--out")
        .arg(&export_path)
        .current_dir(workspace.as_str())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let output = tokio::time::timeout(
        MUSE_USAGE_TIMEOUT,
        crate::process_tree::capture(&mut command),
    )
    .await;
    let output = match output {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => {
            let _ = fs::remove_dir(&export_dir);
            return Err(format!("failed to launch `muse export`: {error}"));
        }
        Err(_) => {
            let _ = fs::remove_dir(&export_dir);
            return Err("Muse usage query timed out after 20 seconds".to_owned());
        }
    };
    if !output.status.success() {
        let _ = fs::remove_file(&export_path);
        let _ = fs::remove_dir(&export_dir);
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("no retained session")
            || stderr.contains("not found")
            || stderr.contains("No session")
        {
            return Ok(format_muse_usage(&MuseUsage::default()));
        }
        return Err(stderr.trim().to_owned());
    }
    let document = (|| {
        let metadata = fs::metadata(&export_path)
            .map_err(|error| format!("Muse export was not readable: {error}"))?;
        if metadata.len() > 16 * 1024 * 1024 {
            return Err("Muse export exceeded the 16 MiB usage-query limit".to_owned());
        }
        fs::read_to_string(&export_path)
            .map_err(|error| format!("Muse export was not readable: {error}"))
    })();
    let _ = fs::remove_file(&export_path);
    let _ = fs::remove_dir(&export_dir);
    let document = document?;
    let value: Value = serde_json::from_str(&document)
        .map_err(|error| format!("Muse export was not valid JSON: {error}"))?;
    let costs = read_muse_model_costs();
    parse_muse_usage(&value, &costs).map(|usage| format_muse_usage(&usage))
}

pub(crate) fn muse_usage_command() -> synchord_protocol::SessionCommand {
    synchord_protocol::SessionCommand {
        name: "usage".to_owned(),
        description: "Show Muse Code session tokens and reference cost, not actual charges"
            .to_owned(),
        input_hint: None,
        aliases: vec!["cost".to_owned()],
        action: synchord_protocol::SessionCommandAction::ShowUsage,
    }
}

/// Presence is configuration evidence, never subscription or charge evidence.
/// Do not retain, emit, or inspect the credential itself or stored auth files.
pub(crate) fn muse_has_api_key_override() -> bool {
    std::env::var_os("META_API_KEY").is_some_and(|value| !value.is_empty())
}

#[derive(Clone, Copy, Debug)]
struct MuseModelCost {
    input: f64,
    cached: f64,
    output: f64,
}

#[derive(Debug, Default, PartialEq)]
struct MuseUsage {
    input_tokens: u64,
    cached_tokens: u64,
    output_tokens: u64,
    reasoning_tokens: u64,
    turns: u64,
    subagents: usize,
    estimated_cost: Option<f64>,
}

fn parse_muse_usage(
    document: &Value,
    model_costs: &HashMap<String, MuseModelCost>,
) -> Result<MuseUsage, String> {
    if document
        .get("export_schema_version")
        .and_then(Value::as_u64)
        != Some(1)
    {
        return Err("unsupported Muse export schema".to_owned());
    }
    let mut result = MuseUsage::default();
    let mut priced_all_events = true;
    let mut saw_usage = false;
    for event in document
        .get("events")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let native = event
            .pointer("/envelope/payload/event")
            .unwrap_or(&Value::Null);
        if native.get("kind").and_then(Value::as_str) != Some("model_completed") {
            continue;
        }
        let Some(usage) = native.get("usage") else {
            continue;
        };
        saw_usage = true;
        let input = value_u64(usage, "input_tokens");
        let cached = value_u64(usage, "cached_tokens");
        let output = value_u64(usage, "output_tokens");
        let reasoning = value_u64(usage, "reasoning_tokens");
        result.input_tokens = result.input_tokens.saturating_add(input);
        result.cached_tokens = result.cached_tokens.saturating_add(cached);
        result.output_tokens = result.output_tokens.saturating_add(output);
        result.reasoning_tokens = result.reasoning_tokens.saturating_add(reasoning);
        let Some(model) = native.get("model").and_then(Value::as_str) else {
            priced_all_events = false;
            continue;
        };
        let Some(cost) = model_costs.get(model) else {
            priced_all_events = false;
            continue;
        };
        let uncached = input.saturating_sub(cached);
        let event_cost = (uncached as f64 * cost.input
            + cached as f64 * cost.cached
            + (output + reasoning) as f64 * cost.output)
            / 1_000_000.0;
        result.estimated_cost = Some(result.estimated_cost.unwrap_or_default() + event_cost);
    }
    if saw_usage && !priced_all_events {
        result.estimated_cost = None;
    } else if !saw_usage {
        result.estimated_cost = Some(0.0);
    }
    if let Some(session) = document
        .get("sessions")
        .and_then(Value::as_array)
        .and_then(|sessions| sessions.first())
    {
        result.turns = value_u64(session, "turn_count");
        result.subagents = session
            .get("accepted_spawns")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
    }
    Ok(result)
}

fn value_u64(value: &Value, key: &str) -> u64 {
    value.get(key).and_then(Value::as_u64).unwrap_or_default()
}

fn format_muse_usage(usage: &MuseUsage) -> String {
    let output = usage.output_tokens.saturating_add(usage.reasoning_tokens);
    let total = usage.input_tokens.saturating_add(output);
    let cost = if usage.input_tokens == 0 && output == 0 {
        "$0.00".to_owned()
    } else {
        usage
            .estimated_cost
            .map(|cost| {
                if cost > 0.0 && cost < 0.01 {
                    "< $0.01".to_owned()
                } else {
                    format!("${cost:.2}")
                }
            })
            .unwrap_or_else(|| "Not available (catalog price missing)".to_owned())
    };
    let subagents = if usage.subagents == 0 {
        "none".to_owned()
    } else {
        usage.subagents.to_string()
    };
    format!(
        "### Muse Code session usage\n\n| Metric | Value |\n| --- | ---: |\n| Input | {} |\n| Cached | {} |\n| Output | {} |\n| Total | {} |\n| Turns | {} |\n| Subagents | {} |\n\n### Billing and subscription\n\n| Information | Status |\n| --- | --- |\n| Current billing source | Not reported |\n| Subscription allowance | Not reported |\n| Actual charge | Not reported |\n\nMuse Code's current machine interfaces do not report these account facts. In the official Muse Code CLI, check `BILLING` in `/status` using the same Agent environment; `/usage` shows subscription allowance when available.\n\n### Reference cost\n\n**API catalog-price estimate (USD): {}**\n\nCalculated from session tokens and cached model prices. This is a reference value, not an invoice or evidence of API charges. It does not measure subscription allowance or remaining credit.\n\n[Official subscription and API-key billing rules](https://dev.meta.ai/docs/muse-code/subscriptions)",
        usage.input_tokens, usage.cached_tokens, output, total, usage.turns, subagents, cost
    )
}

fn read_muse_model_costs() -> HashMap<String, MuseModelCost> {
    let Some(catalog_dir) =
        crate::muse_catalog::data_home().map(|home| home.join("muse/model-catalog"))
    else {
        return HashMap::new();
    };
    let Ok(entries) = fs::read_dir(catalog_dir) else {
        return HashMap::new();
    };
    let mut costs = HashMap::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(metadata) = path.metadata() else {
            continue;
        };
        if !metadata.is_file() || metadata.len() > 1_048_576 {
            continue;
        }
        let Ok(text) = fs::read_to_string(path) else {
            continue;
        };
        costs.extend(parse_muse_model_costs(&text));
    }
    costs
}

fn parse_muse_model_costs(catalog: &str) -> HashMap<String, MuseModelCost> {
    let Ok(value) = serde_json::from_str::<Value>(catalog) else {
        return HashMap::new();
    };
    if value.get("provider_id").and_then(Value::as_str) != Some("meta") {
        return HashMap::new();
    }
    value
        .get("rows")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let model = row.get("model_id")?.as_str()?.to_owned();
            let cost = row.get("cost")?;
            Some((
                model,
                MuseModelCost {
                    input: cost.get("input")?.as_str()?.parse().ok()?,
                    cached: cost.get("cached")?.as_str()?.parse().ok()?,
                    output: cost.get("output")?.as_str()?.parse().ok()?,
                },
            ))
        })
        .collect()
}

fn create_private_directory(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;

        fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    {
        fs::create_dir(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats_public_muse_export_usage() {
        let costs = parse_muse_model_costs(
            r#"{
                "provider_id":"meta",
                "rows":[{"model_id":"muse-test","cost":{"input":"1.00","cached":"0.10","output":"2.00"}}]
            }"#,
        );
        let usage = parse_muse_usage(
            &serde_json::json!({
                "export_schema_version": 1,
                "sessions": [{"turn_count": 2, "accepted_spawns": [{"id":"child"}]}],
                "events": [
                    {"envelope":{"payload":{"event":{
                        "kind":"model_completed",
                        "model":"muse-test",
                        "usage":{"input_tokens":1000,"cached_tokens":250,"output_tokens":100,"reasoning_tokens":50}
                    }}}},
                    {"envelope":{"payload":{"event":{"kind":"other"}}}}
                ]
            }),
            &costs,
        )
        .unwrap();
        assert_eq!(usage.input_tokens, 1000);
        assert_eq!(usage.cached_tokens, 250);
        assert_eq!(usage.output_tokens, 100);
        assert_eq!(usage.reasoning_tokens, 50);
        assert_eq!(usage.turns, 2);
        assert_eq!(usage.subagents, 1);
        assert_eq!(usage.estimated_cost, Some(0.001075));
        let output = format_muse_usage(&usage);
        assert!(output.contains("| Output | 150 |"));
        assert!(output.contains("| Total | 1150 |"));
        assert!(output.contains("API catalog-price estimate (USD): < $0.01"));
        assert!(output.contains("| Actual charge | Not reported |"));
    }

    #[test]
    fn empty_muse_usage_matches_native_zero_state() {
        let output = format_muse_usage(&MuseUsage::default());
        assert!(output.contains("| Input | 0 |"));
        assert!(output.contains("API catalog-price estimate (USD): $0.00"));
        assert!(output.contains("| Actual charge | Not reported |"));
        assert!(output.contains("| Subagents | none |"));
    }

    #[test]
    fn muse_reference_prices_never_establish_billing_or_subscription_allowance() {
        for estimate in [None, Some(0.0), Some(12.34)] {
            let output = format_muse_usage(&MuseUsage {
                input_tokens: 100,
                estimated_cost: estimate,
                ..MuseUsage::default()
            });
            assert!(output.contains("| Current billing source | Not reported |"));
            assert!(output.contains("| Subscription allowance | Not reported |"));
            assert!(output.contains("| Actual charge | Not reported |"));
            assert!(output.contains("not an invoice or evidence of API charges"));
            assert!(output.contains("`BILLING` in `/status`"));
            if let Some(estimate) = estimate {
                assert!(output.contains(&format!("${estimate:.2}")));
            } else {
                assert!(output.contains("Not available (catalog price missing)"));
                assert!(!output.contains("$0.00"));
            }
        }
    }

    #[test]
    fn formats_muse_skills_without_private_paths_or_provenance() {
        let output = format_muse_skills(&serde_json::json!({
            "diagnostics": [{"message":"private diagnostic"}],
            "skills": [{
                "id": "project:test`skill",
                "display_name": "test_skill",
                "scope": "project",
                "activation": "on",
                "description": "A multiline\nuser skill description with ![remote](https://example.invalid/a.png).",
                "path": "/home/private/.muse/secret/SKILL.md",
                "provenance": {"token":"do-not-forward"},
                "context_cost": {"startup_estimated_tokens": 42}
            }]
        }))
        .unwrap();
        assert!(output.contains("### Muse Code enabled skills"));
        assert!(output.contains("test\\_skill"));
        assert!(output.contains("project:testˋskill"));
        assert!(output.contains("~42 startup tokens"));
        assert!(output.contains(
            "A multiline user skill description with \\!\\[remote\\]\\(https://example.invalid/a.png\\)."
        ));
        assert!(output.contains("1 diagnostic"));
        assert!(!output.contains("/home/private"));
        assert!(!output.contains("do-not-forward"));
    }

    #[test]
    fn rejects_unbounded_muse_skill_sets() {
        let skills = (0..=MUSE_SKILLS_LIMIT)
            .map(|index| serde_json::json!({"id": format!("skill-{index}")}))
            .collect::<Vec<_>>();
        let error = format_muse_skills(&serde_json::json!({"skills": skills})).unwrap_err();
        assert!(error.contains("Synchord limit"));
    }
}
