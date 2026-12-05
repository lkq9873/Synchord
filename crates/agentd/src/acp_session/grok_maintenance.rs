//! Grok Build's doctor, inspect summary and disk use
//! (`session.grokMaintenance.*`).
//!
//! The read runs `grok doctor --json`, `grok inspect --json`, `grok du --json`
//! and `grok worktree gc --max-age 7d --dry-run`. A fix or a cleanup runs
//! only when `confirmed` is true. `worktree gc` is never passed `--force`.
//! Inspect is reduced to version, trust, layer paths, compat cells, counts
//! and conflict names. Permission bodies, environment values and MCP headers
//! are not copied onto the page.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use synchord_protocol::{
    AgentKind, ApplyGrokMaintenanceParams, GrokCompatCell, GrokDiskDir, GrokDiskSummary,
    GrokDoctorFinding, GrokFindingRemediation, GrokInspectSummary, GrokMaintenance,
    GrokMaintenanceAction, GrokMaintenanceApply, RpcClient, RpcRequest,
};

use crate::ServerState;
use crate::tool_text::truncate_line;

const READ_TIMEOUT: Duration = Duration::from_secs(25);
const APPLY_TIMEOUT: Duration = Duration::from_secs(45);
const MAX_FINDINGS: usize = 64;
const MAX_CELLS: usize = 48;
const MAX_LAYERS: usize = 16;
const MAX_DIRS: usize = 24;
const LINE: usize = 500;

const CONFIRM: &str = "Confirm this before Grok Build changes anything.";

const NOTE: &str = "Grok Build 1.0.89 `grok doctor --json` lists findings. On an isolated home every automaticRemediation was null, so a fix is offered only when a fresh read shows one. `grok doctor fix` and `grok du --clean` change nothing unless --yes is passed; this page sends that only after confirmed is true. `grok du --clean` was not run while measuring: it talks to a Grove daemon. The cleanup offer is `grok worktree gc --max-age 7d --dry-run` and does not pass --force. Inspect is summarized: projectTrusted, config layer paths, compat cells and counts. Permission bodies, environment values and MCP headers are left out. A conflict is named, not quoted.";

type Error = (i32, String);

pub(crate) async fn handle_request(
    client: &RpcClient,
    state: &Arc<ServerState>,
    request: RpcRequest,
) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    match dispatch(state, &request.method, request.params).await {
        Ok(value) => client.respond_success(request.id, value).await?,
        Err((code, message)) => client.respond_error(request.id, code, message).await?,
    }
    Ok(true)
}

fn parse<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, Error> {
    serde_json::from_value(value).map_err(|error| (-32602, format!("invalid params: {error}")))
}

async fn dispatch(state: &ServerState, method: &str, params: Value) -> Result<Value, Error> {
    if method == "session.grokMaintenance.read" {
        let params: synchord_protocol::GrokMaintenanceParams = parse(params)?;
        let workspace = super::grok_settings::workspace(state, &params.session_id).await?;
        let page = read_page(&workspace).await?;
        return serde_json::to_value(page).map_err(|error| (-32603, error.to_string()));
    }
    let params: ApplyGrokMaintenanceParams = parse(params)?;
    if !params.confirmed {
        return Err((-32000, CONFIRM.to_owned()));
    }
    let workspace = super::grok_settings::workspace(state, &params.session_id).await?;
    let output = apply(&workspace, params.action, params.id.as_deref()).await?;
    let maintenance = read_page(&workspace).await?;
    serde_json::to_value(GrokMaintenanceApply {
        action: params.action,
        output,
        maintenance,
    })
    .map_err(|error| (-32603, error.to_string()))
}

async fn apply(
    workspace: &Path,
    action: GrokMaintenanceAction,
    id: Option<&str>,
) -> Result<String, Error> {
    let args: Vec<String> = match action {
        GrokMaintenanceAction::DoctorFix => {
            let id = id
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .ok_or((-32602, "doctor_fix needs the finding id.".to_owned()))?;
            if !safe_finding_id(id) {
                return Err((
                    -32602,
                    "That finding id cannot be passed to Grok Build.".to_owned(),
                ));
            }
            let fresh = run_grok(workspace, &["doctor", "--json"], READ_TIMEOUT).await;
            let automatic = fresh
                .ok()
                .and_then(|ran| json_stdout(&ran))
                .is_some_and(|value| finding_is_automatic(&value, id));
            if !automatic {
                return Err((-32000, "That finding has no automatic fix.".to_owned()));
            }
            vec![
                "doctor".to_owned(),
                "fix".to_owned(),
                id.to_owned(),
                "--yes".to_owned(),
            ]
        }
        GrokMaintenanceAction::DuClean => {
            vec!["du".to_owned(), "--clean".to_owned(), "--yes".to_owned()]
        }
        GrokMaintenanceAction::DuCleanOrphaned => {
            vec![
                "du".to_owned(),
                "--clean-orphaned".to_owned(),
                "--yes".to_owned(),
            ]
        }
        GrokMaintenanceAction::WorktreeGc => {
            vec![
                "worktree".to_owned(),
                "gc".to_owned(),
                "--max-age".to_owned(),
                "7d".to_owned(),
            ]
        }
    };
    let borrowed: Vec<&str> = args.iter().map(String::as_str).collect();
    let ran = run_grok(workspace, &borrowed, APPLY_TIMEOUT)
        .await
        .map_err(|reason| (-32000, reason))?;
    if ran.status != Some(0) {
        return Err((-32000, failure_text(&ran)));
    }
    Ok(command_output(&ran))
}

fn safe_finding_id(id: &str) -> bool {
    let mut chars = id.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphanumeric() => {}
        _ => return false,
    }
    id.len() <= 128 && chars.all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-')
}

fn finding_is_automatic(doctor: &Value, id: &str) -> bool {
    doctor["findings"].as_array().is_some_and(|findings| {
        findings.iter().any(|finding| {
            finding["id"].as_str() == Some(id)
                && automatic_value(finding.get("automaticRemediation"))
        })
    })
}

fn automatic_value(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Null) | None => false,
        Some(_) => true,
    }
}

async fn read_page(workspace: &Path) -> Result<GrokMaintenance, Error> {
    let (doctor, inspect, disk, cleanup) = tokio::join!(
        run_grok(workspace, &["doctor", "--json"], READ_TIMEOUT),
        run_grok(workspace, &["inspect", "--json"], READ_TIMEOUT),
        run_grok(workspace, &["du", "--json"], READ_TIMEOUT),
        run_grok(
            workspace,
            &["worktree", "gc", "--max-age", "7d", "--dry-run"],
            READ_TIMEOUT,
        ),
    );
    let mut notes = Vec::new();
    let findings = match doctor {
        Ok(ran) => match json_stdout(&ran) {
            Some(value) => summarize_findings(&value),
            None => {
                notes.push("grok doctor --json did not return JSON.".to_owned());
                Vec::new()
            }
        },
        Err(reason) => {
            notes.push(reason);
            Vec::new()
        }
    };
    let inspect = match inspect {
        Ok(ran) => match json_stdout(&ran) {
            Some(value) => summarize_inspect(&value),
            None => {
                notes.push("grok inspect --json did not return JSON.".to_owned());
                empty_inspect()
            }
        },
        Err(reason) => {
            notes.push(reason);
            empty_inspect()
        }
    };
    let disk = match disk {
        Ok(ran) => match json_stdout(&ran) {
            Some(value) => summarize_disk(&value),
            None => {
                notes.push("grok du --json did not return JSON.".to_owned());
                empty_disk()
            }
        },
        Err(reason) => {
            notes.push(reason);
            empty_disk()
        }
    };
    let cleanup_offer = match cleanup {
        Ok(ran) if ran.status == Some(0) => one_block(&ran.stdout, 4_000),
        Ok(ran) => {
            notes.push(failure_text(&ran));
            String::new()
        }
        Err(reason) => {
            notes.push(reason);
            String::new()
        }
    };
    let mut note = NOTE.to_owned();
    if !notes.is_empty() {
        note.push(' ');
        note.push_str(&notes.join(" "));
    }
    Ok(GrokMaintenance {
        findings,
        inspect,
        disk,
        cleanup_offer,
        note: truncate_line(&note, 4_000),
    })
}

fn empty_inspect() -> GrokInspectSummary {
    GrokInspectSummary {
        grok_version: None,
        project_trusted: None,
        config_layers: Vec::new(),
        compat: Vec::new(),
        hook_count: 0,
        skill_count: 0,
        mcp_count: 0,
        plugin_count: 0,
        agent_count: 0,
        conflicts: Vec::new(),
    }
}

fn empty_disk() -> GrokDiskSummary {
    GrokDiskSummary {
        grok_home: None,
        total_bytes: None,
        volume_available_bytes: None,
        top_level: Vec::new(),
        unclassified_reason: None,
        worktree_count: 0,
        registry: None,
    }
}

fn summarize_findings(value: &Value) -> Vec<GrokDoctorFinding> {
    let Some(findings) = value["findings"].as_array() else {
        return Vec::new();
    };
    findings
        .iter()
        .filter_map(|finding| {
            let id = finding["id"].as_str()?.trim();
            if !safe_finding_id(id) {
                return None;
            }
            let remediation = finding.get("remediation").and_then(remediation_of);
            Some(GrokDoctorFinding {
                id: id.to_owned(),
                disposition: one_line(finding["disposition"].as_str().unwrap_or("issue"), 64),
                message: one_line(finding["message"].as_str().unwrap_or(""), LINE),
                note: finding["note"]
                    .as_str()
                    .map(|note| one_line(note, LINE))
                    .filter(|note| !note.is_empty()),
                remediation,
                automatic: automatic_value(finding.get("automaticRemediation")),
            })
        })
        .take(MAX_FINDINGS)
        .collect()
}

fn remediation_of(value: &Value) -> Option<GrokFindingRemediation> {
    let object = value.as_object()?;
    let fix = object.get("fix").and_then(Value::as_str)?;
    let fix = one_line(fix, LINE);
    if fix.is_empty() {
        return None;
    }
    let config_path = object
        .get("configPath")
        .and_then(Value::as_str)
        .map(|path| one_line(path, 512))
        .filter(|path| !path.is_empty());
    Some(GrokFindingRemediation { fix, config_path })
}

fn summarize_inspect(value: &Value) -> GrokInspectSummary {
    GrokInspectSummary {
        grok_version: value["grokVersion"]
            .as_str()
            .map(|version| one_line(version, 80))
            .filter(|version| !version.is_empty()),
        project_trusted: value["projectTrusted"].as_bool(),
        config_layers: layer_names(&value["configSources"]["layers"]),
        compat: cells(&value["externalCompat"]["cells"]),
        hook_count: count_of(&value["hooks"]),
        skill_count: count_of(&value["skills"]),
        mcp_count: count_of(&value["mcpServers"]),
        plugin_count: count_of(&value["plugins"]),
        agent_count: count_of(&value["agents"]),
        conflicts: conflict_names(&value["conflicts"]),
    }
}

fn layer_names(value: &Value) -> Vec<String> {
    let Some(layers) = value.as_array() else {
        return Vec::new();
    };
    layers
        .iter()
        .filter_map(|layer| {
            if let Some(text) = layer.as_str() {
                return Some(one_line(text, 512)).filter(|text| !text.is_empty());
            }
            let object = layer.as_object()?;
            for key in ["path", "file", "name", "id", "source"] {
                if let Some(text) = object.get(key).and_then(Value::as_str) {
                    let text = one_line(text, 512);
                    if !text.is_empty() {
                        return Some(text);
                    }
                }
            }
            None
        })
        .take(MAX_LAYERS)
        .collect()
}

fn cells(value: &Value) -> Vec<GrokCompatCell> {
    let Some(cells) = value.as_array() else {
        return Vec::new();
    };
    cells
        .iter()
        .filter_map(|cell| {
            Some(GrokCompatCell {
                vendor: one_line(cell["vendor"].as_str()?, 64),
                surface: one_line(cell["surface"].as_str()?, 64),
                enabled: cell["enabled"].as_bool()?,
                source: one_line(cell["source"].as_str().unwrap_or(""), 64),
            })
        })
        .filter(|cell| !cell.vendor.is_empty() && !cell.surface.is_empty())
        .take(MAX_CELLS)
        .collect()
}

fn conflict_names(value: &Value) -> Vec<String> {
    match value {
        Value::Array(items) => items
            .iter()
            .filter_map(|item| {
                if let Some(text) = item.as_str() {
                    return Some(one_line(text, 180)).filter(|text| !text.is_empty());
                }
                let object = item.as_object()?;
                for key in ["key", "name", "path", "id"] {
                    if let Some(text) = object.get(key).and_then(Value::as_str) {
                        let text = one_line(text, 180);
                        if !text.is_empty() {
                            return Some(text);
                        }
                    }
                }
                None
            })
            .take(32)
            .collect(),
        Value::Object(map) => map.keys().take(32).map(|key| one_line(key, 180)).collect(),
        _ => Vec::new(),
    }
}

fn count_of(value: &Value) -> u32 {
    match value {
        Value::Array(items) => items.len().min(u32::MAX as usize) as u32,
        Value::Object(map) => map.len().min(u32::MAX as usize) as u32,
        Value::Number(number) => number.as_u64().unwrap_or(0).min(u64::from(u32::MAX)) as u32,
        _ => 0,
    }
}

fn summarize_disk(value: &Value) -> GrokDiskSummary {
    let top_level = value["top_level_dirs"]
        .as_array()
        .map(|dirs| {
            dirs.iter()
                .filter_map(|dir| {
                    let name = one_line(dir["name"].as_str()?, 128);
                    if name.is_empty() {
                        return None;
                    }
                    let bytes = dir["bytes"].as_u64().unwrap_or(0);
                    Some(GrokDiskDir { name, bytes })
                })
                .take(MAX_DIRS)
                .collect()
        })
        .unwrap_or_default();
    GrokDiskSummary {
        grok_home: value["grok_home"]
            .as_str()
            .map(|path| one_line(path, 512))
            .filter(|path| !path.is_empty()),
        total_bytes: value["total_bytes"].as_u64(),
        volume_available_bytes: value["volume_available_bytes"].as_u64(),
        top_level,
        unclassified_reason: value["unclassified_reason"]
            .as_str()
            .map(|reason| one_line(reason, LINE))
            .filter(|reason| !reason.is_empty()),
        worktree_count: count_of(&value["worktrees"]),
        registry: value["registry"]
            .as_str()
            .map(|registry| one_line(registry, 64))
            .filter(|registry| !registry.is_empty()),
    }
}

struct Ran {
    status: Option<i32>,
    stdout: String,
    stderr: String,
}

fn json_stdout(ran: &Ran) -> Option<Value> {
    let text = ran.stdout.trim();
    if text.is_empty() {
        return None;
    }
    serde_json::from_str(text).ok()
}

fn command_output(ran: &Ran) -> String {
    let mut text = ran.stdout.trim().to_owned();
    if text.is_empty() {
        text = ran.stderr.trim().to_owned();
    }
    one_block(&text, 4_000)
}

fn failure_text(ran: &Ran) -> String {
    let mut text = format!(
        "Grok Build exited {}.",
        ran.status
            .map(|code| code.to_string())
            .unwrap_or_else(|| "without a status".to_owned())
    );
    let stdout = ran.stdout.trim();
    let stderr = ran.stderr.trim();
    if !stdout.is_empty() {
        text.push(' ');
        text.push_str(stdout);
    }
    if !stderr.is_empty() {
        text.push(' ');
        text.push_str(stderr);
    }
    one_line(&text, 2_000)
}

async fn run_grok(workspace: &Path, args: &[&str], timeout: Duration) -> Result<Ran, String> {
    let program = crate::agent_registry::launch_for(AgentKind::Grok).command;
    let mut command = tokio::process::Command::new(&program);
    command
        .args(args)
        .current_dir(workspace)
        .envs([crate::grok_update::no_self_update()])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let child = command
        .spawn()
        .map_err(|error| format!("Grok Build could not be started. {error}"))?;
    match tokio::time::timeout(timeout, child.wait_with_output()).await {
        Ok(Ok(output)) => Ok(Ran {
            status: output.status.code(),
            stdout: lossy_limit(&output.stdout, 256 * 1024),
            stderr: lossy_limit(&output.stderr, 64 * 1024),
        }),
        Ok(Err(error)) => Err(format!("Grok Build could not be read. {error}")),
        Err(_) => Err("Grok Build did not finish in time.".to_owned()),
    }
}

fn lossy_limit(bytes: &[u8], limit: usize) -> String {
    let end = bytes.len().min(limit);
    let mut end = end;
    while end > 0
        && !std::str::from_utf8(&bytes[..end]).is_ok()
        && (bytes[end - 1] & 0b1100_0000) == 0b1000_0000
    {
        end -= 1;
    }
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

fn one_line(text: &str, limit: usize) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    truncate_line(flat.trim(), limit)
}

fn one_block(text: &str, limit: usize) -> String {
    let flat: String = text
        .chars()
        .map(|c| {
            if c == '\n' || c == '\t' {
                c
            } else if c.is_control() {
                ' '
            } else {
                c
            }
        })
        .collect();
    truncate_line(flat.trim(), limit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn inspect_summary_keeps_names_and_drops_secret_bodies() {
        let value = json!({
            "grokVersion": "1.0.89",
            "projectTrusted": true,
            "projectInstructions": "SECRET-INSTRUCTIONS",
            "permissions": {"allow": ["SECRET-RULE"]},
            "hooks": [],
            "skills": [{"name": "demo", "body": "SECRET-SKILL"}],
            "agents": [],
            "plugins": {},
            "mcpServers": [{"name": "probe", "headers": {"Authorization": "SECRET-HEADER"}}],
            "configSources": {"layers": [{"path": "/home/person/.grok/config.toml", "body": "SECRET-BODY"}]},
            "externalCompat": {"cells": [{
                "vendor": "claude",
                "surface": "skills",
                "enabled": true,
                "source": "default",
                "token": "SECRET-CELL"
            }]},
            "conflicts": [{"key": "compat.claude.skills", "value": "SECRET-CONFLICT"}]
        });
        let summary = summarize_inspect(&value);
        let text = serde_json::to_string(&summary).unwrap();
        assert!(text.contains("1.0.89"), "{text}");
        assert!(text.contains("/home/person/.grok/config.toml"), "{text}");
        assert!(text.contains("compat.claude.skills"), "{text}");
        assert_eq!(summary.mcp_count, 1);
        assert_eq!(summary.skill_count, 1);
        assert_eq!(summary.plugin_count, 0);
        for secret in [
            "SECRET-INSTRUCTIONS",
            "SECRET-RULE",
            "SECRET-SKILL",
            "SECRET-HEADER",
            "SECRET-BODY",
            "SECRET-CELL",
            "SECRET-CONFLICT",
        ] {
            assert!(!text.contains(secret), "{secret} leaked: {text}");
        }
    }

    #[test]
    fn a_null_automatic_remediation_is_not_a_fix() {
        let doctor = json!({"findings": [
            {"id": "clipboard.delivery-unavailable", "automaticRemediation": {"command": "fixture"}},
            {"id": "terminal.limited-color", "automaticRemediation": null}
        ]});
        assert!(finding_is_automatic(
            &doctor,
            "clipboard.delivery-unavailable"
        ));
        assert!(!finding_is_automatic(&doctor, "terminal.limited-color"));
        assert!(!safe_finding_id("--force"));
        assert!(safe_finding_id("clipboard.delivery-unavailable"));
    }
}
