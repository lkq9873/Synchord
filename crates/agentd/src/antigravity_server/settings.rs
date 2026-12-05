//! Antigravity's global settings (`agent.settings.read` / `agent.settings.set`)
//! and AI credits reading (`/credits`).
//!
//! Measured against `language_server` 2.34.0 and `agy` CLI 1.5.12:
//! - The language server stores shared settings in `~/.gemini/config/config.json`
//!   under `userSettings`, read via `JetboxSubscribeToState` and merged via
//!   `JetboxWriteState`. It never reads `~/.gemini/antigravity-cli/settings.json`
//!   (which belongs to the standalone `agy` CLI).
//! - Synchord isolates every conversation in its own private project with a
//!   conversation-scoped `permissionPreset` (`policy.rs`). In 2.34.0's
//!   `ApplySettingsToConfig`, any preset other than `AGENT_PERMISSION_PRESET_NONE`
//!   overrides `UserSettings.enableTerminalSandbox` and
//!   `UserSettings.nonWorkspaceFileAccessPolicy`, so neither affects Synchord
//!   conversations. Those keys are reported as read-only/CLI-only and refused on
//!   write rather than pretending to take effect.
//! - Keys that genuinely apply to Synchord conversations:
//!   - `useAiCredits` (`config.json`, CLI equivalent `useG1Credits`): read live
//!     by `Server.useAICredits()` on every model request and forwarded on
//!     `cascadeConfig.plannerConfig.useAiCredits`.
//!   - `queuedMessageDeliveryStrategy` (`config.json`, CLI equivalent
//!     `queuedMessages`): controls whether follow-up messages sent while a turn
//!     is running steer at the next invocation or wait until idle.
//!   - `sandboxProxy` (`config.json` `sandboxProxy.http.{address, certFile}`):
//!     unconditionally applied by `ApplySettingsToConfig` to sandboxed commands.
//!     Proxy credentials (`password`) are never read, echoed, or accepted here.
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use serde_json::{Value, json};
use synchord_protocol::{
    AgentCreditsBalance, AgentKind, AgentSettingField, AgentSettingKey, AgentSettingSource,
    AgentSettings, AgentSettingsWrite,
};

use super::{connect::Client, shared};

const READ_TIMEOUT: Duration = Duration::from_secs(10);
const WRITE_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_CLI_SETTINGS_BYTES: u64 = 1024 * 1024;

pub(crate) const KEY_USE_AI_CREDITS: &str = "useAiCredits";
pub(crate) const KEY_QUEUED_DELIVERY: &str = "queuedMessageDeliveryStrategy";
pub(crate) const KEY_ARTIFACT_REVIEW_MODE: &str = "artifactReviewMode";
pub(crate) const KEY_SANDBOX_PROXY: &str = "sandboxProxy";
pub(crate) const KEY_ALLOW_NON_WORKSPACE_ACCESS: &str = "allowNonWorkspaceAccess";
pub(crate) const KEY_ENABLE_TERMINAL_SANDBOX: &str = "enableTerminalSandbox";

const DELIVERY_NEXT_INVOCATION_WIRE: &str = "MESSAGE_DELIVERY_STRATEGY_NEXT_INVOCATION";
const DELIVERY_WHEN_IDLE_WIRE: &str = "MESSAGE_DELIVERY_STRATEGY_WHEN_IDLE";
const DELIVERY_NEXT_INVOCATION: &str = "next_invocation";
const DELIVERY_WHEN_IDLE: &str = "when_idle";

const ARTIFACT_REVIEW_ALWAYS_WIRE: &str = "ARTIFACT_REVIEW_MODE_ALWAYS";
const ARTIFACT_REVIEW_AUTO_WIRE: &str = "ARTIFACT_REVIEW_MODE_AUTO";
const ARTIFACT_REVIEW_TURBO_WIRE: &str = "ARTIFACT_REVIEW_MODE_TURBO";
const ARTIFACT_REVIEW_ALWAYS: &str = "asks-for-review";
const ARTIFACT_REVIEW_AUTO: &str = "agent-decides";
const ARTIFACT_REVIEW_TURBO: &str = "always-proceed";

/// Catalog of Antigravity global settings shown by `agent.settings.read`.
/// Writable entries genuinely take effect in Synchord conversations; non-writable
/// entries explain why they belong to the standalone `agy` CLI or are superseded
/// by per-conversation Permission mode / `/add-dir`.
pub(crate) fn catalog() -> Vec<AgentSettingKey> {
    vec![
        AgentSettingKey {
            key: KEY_USE_AI_CREDITS.into(),
            kind: "boolean".into(),
            description:
                "Use Google One AI credits for model calls once your plan's quota runs out.".into(),
            writable: true,
            note: Some(
                "Stored in Antigravity's shared config.json as useAiCredits (the agy CLI uses useG1Credits in ~/.gemini/antigravity-cli/settings.json). Applied live by the language server on model requests."
                    .into(),
            ),
            cli_key: Some("useG1Credits".into()),
            cli_only: false,
            default_value: Some(json!(false)),
            choices: Vec::new(),
            fields: Vec::new(),
        },
        AgentSettingKey {
            key: KEY_QUEUED_DELIVERY.into(),
            kind: "enum".into(),
            description:
                "When a follow-up message sent while Antigravity is working is delivered: next_invocation steers at the next step; when_idle waits until the current turn finishes."
                    .into(),
            writable: true,
            note: Some(
                "Stored in Antigravity's shared config.json as queuedMessageDeliveryStrategy (the agy CLI uses queuedMessages in ~/.gemini/antigravity-cli/settings.json)."
                    .into(),
            ),
            cli_key: Some("queuedMessages".into()),
            cli_only: false,
            default_value: Some(json!(DELIVERY_NEXT_INVOCATION)),
            choices: vec![
                DELIVERY_NEXT_INVOCATION.into(),
                DELIVERY_WHEN_IDLE.into(),
            ],
            fields: Vec::new(),
        },
        AgentSettingKey {
            key: KEY_ARTIFACT_REVIEW_MODE.into(),
            kind: "enum".into(),
            description:
                "Whether Antigravity pauses for human artifact review before proceeding: asks-for-review always pauses; agent-decides lets Antigravity choose; always-proceed continues without pausing."
                    .into(),
            writable: true,
            note: Some(
                "Stored in Antigravity's shared config.json as artifactReviewMode (the agy CLI uses artifactReviewPolicy in ~/.gemini/antigravity-cli/settings.json). Forwarded on every turn in cascadeConfig.plannerConfig.toolConfig.notifyUser.artifactReviewMode."
                    .into(),
            ),
            cli_key: Some("artifactReviewPolicy".into()),
            cli_only: false,
            default_value: Some(json!(ARTIFACT_REVIEW_AUTO)),
            choices: vec![
                ARTIFACT_REVIEW_ALWAYS.into(),
                ARTIFACT_REVIEW_AUTO.into(),
                ARTIFACT_REVIEW_TURBO.into(),
            ],
            fields: Vec::new(),
        },
        AgentSettingKey {
            key: KEY_SANDBOX_PROXY.into(),
            kind: "object".into(),
            description:
                "HTTP proxy and CA certificate file used inside Antigravity's terminal sandbox (sandboxProxy.http). Set both address and certFile to enable; clear the setting to disable."
                    .into(),
            writable: true,
            note: Some(
                "Applied by the language server to every sandboxed command (Automatic in sandbox and Auto modes), regardless of conversation project. Proxy passwords are never read, echoed or accepted here; changing the proxy address clears any stored proxy username and password."
                    .into(),
            ),
            cli_key: Some("sandboxProxy".into()),
            cli_only: false,
            default_value: None,
            choices: Vec::new(),
            fields: vec![
                AgentSettingField {
                    key: "address".into(),
                    kind: "string".into(),
                    description: "HTTP or HTTPS proxy URL (for example http://127.0.0.1:8080)."
                        .into(),
                    required: true,
                },
                AgentSettingField {
                    key: "certFile".into(),
                    kind: "string".into(),
                    description:
                        "Path to the PEM CA certificate file trusted inside the terminal sandbox."
                            .into(),
                    required: true,
                },
            ],
        },
        AgentSettingKey {
            key: KEY_ALLOW_NON_WORKSPACE_ACCESS.into(),
            kind: "boolean".into(),
            description: "Allow access to files outside the workspace.".into(),
            writable: false,
            note: Some(
                "CLI-only: agy reads allowNonWorkspaceAccess from ~/.gemini/antigravity-cli/settings.json, which the language server never reads. In Synchord, each conversation uses an isolated private project whose Permission mode and /add-dir control file access (overriding config.json's nonWorkspaceFileAccessPolicy)."
                    .into(),
            ),
            cli_key: Some("allowNonWorkspaceAccess".into()),
            cli_only: true,
            default_value: None,
            choices: Vec::new(),
            fields: Vec::new(),
        },
        AgentSettingKey {
            key: KEY_ENABLE_TERMINAL_SANDBOX.into(),
            kind: "boolean".into(),
            description: "Run terminal commands inside Antigravity's terminal sandbox.".into(),
            writable: false,
            note: Some(
                "Not effective in Synchord conversations: each conversation sets its own permission preset (Automatic in sandbox and Auto enable the sandbox; Full access, Accept edits and Ask disable it), which overrides config.json's enableTerminalSandbox. The agy CLI reads its own copy from ~/.gemini/antigravity-cli/settings.json."
                    .into(),
            ),
            cli_key: Some("enableTerminalSandbox".into()),
            cli_only: false,
            default_value: None,
            choices: Vec::new(),
            fields: Vec::new(),
        },
    ]
}

/// Read Antigravity's global settings, configuration sources, and AI credits balance.
pub(crate) async fn read() -> Result<AgentSettings, String> {
    let client = shared().client().await?;
    read_with_client(&client, &shared().config_folder()).await
}

/// Write one writable Antigravity setting via `JetboxWriteState`, then read back
/// via `JetboxSubscribeToState` to verify the server persisted it.
pub(crate) async fn set(key: &str, value: Option<Value>) -> Result<AgentSettingsWrite, String> {
    let catalog = catalog();
    let entry = catalog
        .iter()
        .find(|item| item.key == key)
        .ok_or_else(|| format!("{key} is not an Antigravity setting Synchord manages."))?;
    if !entry.writable {
        let reason = entry
            .note
            .as_deref()
            .unwrap_or("This setting cannot be changed here.");
        return Err(format!("{key} is read-only here. {reason}"));
    }

    let _ = build_write_patch(key, value.as_ref(), None)?;
    let client = shared().client().await?;
    let config_folder = shared().config_folder();
    let before_raw = read_server_user_settings(&client).await?;
    let previous_effective = effective_values(&before_raw).get(key).cloned();
    let previous_proxy_address = before_raw
        .pointer("/sandboxProxy/http/address")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let (patch, expected) = build_write_patch(key, value.as_ref(), previous_proxy_address)?;

    client
        .call_with_timeout(
            "JetboxWriteState",
            &json!({"userConfig": {"userSettings": patch}}),
            WRITE_TIMEOUT,
        )
        .await?;

    let settings = read_with_client(&client, &config_folder).await?;
    let effective = settings.values.get(key).cloned();
    let verified = effective == expected;
    if !verified {
        return Err(format!(
            "Antigravity accepted the write for {key}, but reading state back did not match the requested value."
        ));
    }
    Ok(AgentSettingsWrite {
        settings,
        key: key.to_owned(),
        previous_effective,
        effective,
        verified,
    })
}

/// Read the AI credits balance alone for local `/credits` and status formatting.
pub(crate) async fn read_credits() -> Result<(AgentCreditsBalance, bool), String> {
    let client = shared().client().await?;
    let empty = json!({});
    let (status, user_settings) = tokio::join!(
        client.call("GetUserStatus", &empty),
        read_server_user_settings(&client),
    );
    let credits = match status {
        Ok(value) => credits_from_status(&value),
        Err(error) => return Err(error),
    };
    let use_ai_credits = user_settings
        .ok()
        .and_then(|s| s.get(KEY_USE_AI_CREDITS).and_then(Value::as_bool))
        .unwrap_or(false);
    Ok((credits, use_ai_credits))
}

/// Live per-turn settings read once from `JetboxSubscribeToState` instead of
/// caching per server generation: Antigravity's own app and CLI write the same
/// `config.json`, and 2.34.0 reloads external edits immediately without a server
/// restart, so caching stale `useAiCredits` or `artifactReviewMode` would
/// override changes made outside Synchord.
pub(crate) struct TurnSettings {
    pub(crate) use_ai_credits: bool,
    pub(crate) artifact_review_mode: Option<&'static str>,
    pub(crate) queued_delivery_strategy: &'static str,
}

fn turn_settings_from_user_settings(settings: &Value) -> TurnSettings {
    let use_ai_credits = settings
        .get(KEY_USE_AI_CREDITS)
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let artifact_review_mode = Some(artifact_review_wire(
        settings
            .get(KEY_ARTIFACT_REVIEW_MODE)
            .and_then(Value::as_str),
    ));
    let queued_delivery_strategy = match settings.get(KEY_QUEUED_DELIVERY).and_then(Value::as_str) {
        Some(DELIVERY_WHEN_IDLE_WIRE) => DELIVERY_WHEN_IDLE_WIRE,
        _ => DELIVERY_NEXT_INVOCATION_WIRE,
    };
    TurnSettings {
        use_ai_credits,
        artifact_review_mode,
        queued_delivery_strategy,
    }
}

pub(crate) async fn turn_settings(client: &Client) -> TurnSettings {
    let Ok(Ok(settings)) =
        tokio::time::timeout(Duration::from_secs(2), read_server_user_settings(client)).await
    else {
        return TurnSettings {
            use_ai_credits: false,
            artifact_review_mode: None,
            queued_delivery_strategy: DELIVERY_NEXT_INVOCATION_WIRE,
        };
    };
    turn_settings_from_user_settings(&settings)
}

/// Normalized policy label (`asks-for-review`, `agent-decides`, `always-proceed`)
/// for `session.artifacts.list`.
pub(crate) async fn artifact_review_policy(client: &Client) -> Option<String> {
    let settings = tokio::time::timeout(Duration::from_secs(2), read_server_user_settings(client))
        .await
        .ok()?
        .ok()?;
    let wire = artifact_review_wire(
        settings
            .get(KEY_ARTIFACT_REVIEW_MODE)
            .and_then(Value::as_str),
    );
    Some(normalize_artifact_review_mode(Some(wire)).to_owned())
}

async fn read_with_client(client: &Client, config_folder: &Path) -> Result<AgentSettings, String> {
    let empty = json!({});
    let (user_settings, status) = tokio::join!(
        read_server_user_settings(client),
        client.call("GetUserStatus", &empty),
    );
    let user_settings = user_settings?;

    let values = effective_values(&user_settings);
    let mut sources = vec![server_config_source(config_folder, &user_settings)];
    if let Some(cli_source) = cli_settings_source(config_folder) {
        sources.push(cli_source);
    }
    let credits = Some(match status {
        Ok(value) => credits_from_status(&value),
        Err(_) => AgentCreditsBalance {
            available: false,
            credit_type: None,
            balance: None,
            minimum_for_usage: None,
            plan_name: None,
            detail: Some("Antigravity did not return account status for AI credits.".into()),
        },
    });
    Ok(AgentSettings {
        agent: AgentKind::Antigravity,
        keys: catalog(),
        values,
        sources,
        credits,
    })
}

pub(super) async fn read_server_user_settings(client: &Client) -> Result<Value, String> {
    let mut stream = client.stream("JetboxSubscribeToState", &json!({})).await?;
    let first = tokio::time::timeout(READ_TIMEOUT, stream.next())
        .await
        .map_err(|_| "Reading Antigravity settings timed out".to_owned())??
        .ok_or_else(|| "Antigravity settings stream ended without state".to_owned())?;
    Ok(first
        .pointer("/userConfig/userSettings")
        .cloned()
        .unwrap_or_else(|| json!({})))
}

fn effective_values(user_settings: &Value) -> BTreeMap<String, Value> {
    let mut values = BTreeMap::new();
    let use_ai = user_settings
        .get(KEY_USE_AI_CREDITS)
        .and_then(Value::as_bool)
        .unwrap_or(false);
    values.insert(KEY_USE_AI_CREDITS.into(), json!(use_ai));

    let delivery = normalize_delivery_strategy(
        user_settings
            .get(KEY_QUEUED_DELIVERY)
            .and_then(Value::as_str),
    );
    values.insert(KEY_QUEUED_DELIVERY.into(), json!(delivery));

    let review_mode = normalize_artifact_review_mode(
        user_settings
            .get(KEY_ARTIFACT_REVIEW_MODE)
            .and_then(Value::as_str),
    );
    values.insert(KEY_ARTIFACT_REVIEW_MODE.into(), json!(review_mode));

    if let Some(proxy) = sanitized_sandbox_proxy(user_settings.get(KEY_SANDBOX_PROXY)) {
        values.insert(KEY_SANDBOX_PROXY.into(), proxy);
    }
    values
}

fn server_config_source(config_folder: &Path, user_settings: &Value) -> AgentSettingSource {
    let mut values = BTreeMap::new();
    if let Some(v) = user_settings
        .get(KEY_USE_AI_CREDITS)
        .and_then(Value::as_bool)
    {
        values.insert(KEY_USE_AI_CREDITS.into(), json!(v));
    }
    if let Some(raw) = user_settings
        .get(KEY_QUEUED_DELIVERY)
        .and_then(Value::as_str)
    {
        values.insert(
            KEY_QUEUED_DELIVERY.into(),
            json!(normalize_delivery_strategy(Some(raw))),
        );
    }
    if let Some(raw) = user_settings
        .get(KEY_ARTIFACT_REVIEW_MODE)
        .and_then(Value::as_str)
    {
        values.insert(
            KEY_ARTIFACT_REVIEW_MODE.into(),
            json!(normalize_artifact_review_mode(Some(raw))),
        );
    }
    if let Some(proxy) = sanitized_sandbox_proxy(user_settings.get(KEY_SANDBOX_PROXY)) {
        values.insert(KEY_SANDBOX_PROXY.into(), proxy);
    }
    if let Some(v) = user_settings
        .get(KEY_ENABLE_TERMINAL_SANDBOX)
        .and_then(Value::as_bool)
    {
        values.insert(KEY_ENABLE_TERMINAL_SANDBOX.into(), json!(v));
    }
    if let Some(v) = user_settings
        .get("nonWorkspaceFileAccessPolicy")
        .and_then(Value::as_str)
    {
        values.insert("nonWorkspaceFileAccessPolicy".into(), json!(v));
    }
    AgentSettingSource {
        scope: "server_config".into(),
        writable: true,
        path: Some(
            config_folder
                .join("config.json")
                .to_string_lossy()
                .into_owned(),
        ),
        values,
    }
}

/// Read only safe, non-secret keys from `~/.gemini/antigravity-cli/settings.json`
/// when present, so the user can see what their standalone `agy` CLI holds
/// separately from the language server.
fn cli_settings_source(config_folder: &Path) -> Option<AgentSettingSource> {
    let path = cli_settings_path(config_folder)?;
    let raw = load_json_object(&path)?;
    let mut values = BTreeMap::new();
    for key in [
        KEY_ALLOW_NON_WORKSPACE_ACCESS,
        KEY_ENABLE_TERMINAL_SANDBOX,
        "useG1Credits",
        "queuedMessages",
        "artifactReviewPolicy",
    ] {
        if let Some(value) = raw.get(key)
            && matches!(value, Value::Bool(_) | Value::String(_))
        {
            values.insert(key.into(), value.clone());
        }
    }
    if let Some(proxy) = sanitized_sandbox_proxy(raw.get(KEY_SANDBOX_PROXY)) {
        values.insert(KEY_SANDBOX_PROXY.into(), proxy);
    }
    Some(AgentSettingSource {
        scope: "cli_settings".into(),
        writable: false,
        path: Some(path.to_string_lossy().into_owned()),
        values,
    })
}

fn cli_settings_path(config_folder: &Path) -> Option<PathBuf> {
    // config_folder is `<home>/.gemini/config`.
    let gemini_dir = config_folder.parent()?;
    Some(gemini_dir.join("antigravity-cli").join("settings.json"))
}

fn load_json_object(path: &Path) -> Option<serde_json::Map<String, Value>> {
    let meta = match fs::metadata(path) {
        Ok(meta) if meta.is_file() && meta.len() <= MAX_CLI_SETTINGS_BYTES => meta,
        Ok(_) => return None,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        Err(_) => return None,
    };
    let _ = meta;
    let text = fs::read_to_string(path).ok()?;
    if text.trim().is_empty() {
        return Some(serde_json::Map::new());
    }
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(map)) => Some(map),
        _ => None,
    }
}

fn normalize_delivery_strategy(raw: Option<&str>) -> &'static str {
    match raw {
        Some(DELIVERY_WHEN_IDLE_WIRE | DELIVERY_WHEN_IDLE) => DELIVERY_WHEN_IDLE,
        _ => DELIVERY_NEXT_INVOCATION,
    }
}

fn artifact_review_wire(raw: Option<&str>) -> &'static str {
    match raw {
        Some(ARTIFACT_REVIEW_ALWAYS_WIRE | ARTIFACT_REVIEW_ALWAYS) => ARTIFACT_REVIEW_ALWAYS_WIRE,
        Some(ARTIFACT_REVIEW_TURBO_WIRE | ARTIFACT_REVIEW_TURBO) => ARTIFACT_REVIEW_TURBO_WIRE,
        _ => ARTIFACT_REVIEW_AUTO_WIRE,
    }
}

fn normalize_artifact_review_mode(raw: Option<&str>) -> &'static str {
    match raw {
        Some(ARTIFACT_REVIEW_ALWAYS_WIRE | ARTIFACT_REVIEW_ALWAYS) => ARTIFACT_REVIEW_ALWAYS,
        Some(ARTIFACT_REVIEW_TURBO_WIRE | ARTIFACT_REVIEW_TURBO) => ARTIFACT_REVIEW_TURBO,
        _ => ARTIFACT_REVIEW_AUTO,
    }
}

/// Extract `{address, certFile}` from `sandboxProxy.http` only when both are
/// non-empty strings. Credentials (`username`, `password`) are never read back.
fn sanitized_sandbox_proxy(value: Option<&Value>) -> Option<Value> {
    let http = value?.get("http")?;
    let address = http.get("address").and_then(Value::as_str)?.trim();
    let cert_file = http.get("certFile").and_then(Value::as_str)?.trim();
    if address.is_empty() || cert_file.is_empty() {
        return None;
    }
    Some(json!({
        "address": address,
        "certFile": cert_file,
    }))
}

/// Parse Google One AI credits from `GetUserStatus`. Reports `available: false`
/// and `balance: None` when absent (never fabricates zero).
pub(crate) fn credits_from_status(status: &Value) -> AgentCreditsBalance {
    let plan_name = [
        "/userStatus/userTier/name",
        "/userStatus/planStatus/planInfo/planName",
        "/userStatus/planInfo/planName",
    ]
    .into_iter()
    .filter_map(|ptr| status.pointer(ptr).and_then(Value::as_str))
    .map(str::trim)
    .find(|name| !name.is_empty())
    .map(str::to_owned);

    let g1 = status
        .pointer("/userStatus/userTier/availableCredits")
        .and_then(Value::as_array)
        .and_then(|credits| {
            credits.iter().find(|entry| {
                entry.get("creditType").and_then(Value::as_str) == Some("GOOGLE_ONE_AI")
                    || entry.get("creditType").and_then(Value::as_i64) == Some(1)
            })
        });

    if let Some(entry) = g1 {
        let balance = parse_credit_int(entry.get("creditAmount"));
        let minimum_for_usage = parse_credit_int(entry.get("minimumCreditAmountForUsage"));
        return AgentCreditsBalance {
            available: balance.is_some(),
            credit_type: Some("GOOGLE_ONE_AI".into()),
            balance,
            minimum_for_usage,
            plan_name,
            detail: if balance.is_none() {
                Some("Google One AI credits entry did not include a readable balance.".into())
            } else {
                None
            },
        };
    }

    AgentCreditsBalance {
        available: false,
        credit_type: None,
        balance: None,
        minimum_for_usage: None,
        plan_name,
        detail: Some("No Google One AI credits balance is reported for this account tier.".into()),
    }
}

fn parse_credit_int(value: Option<&Value>) -> Option<i64> {
    let value = value?;
    value
        .as_i64()
        .or_else(|| value.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
}

fn build_write_patch(
    key: &str,
    value: Option<&Value>,
    previous_proxy_address: Option<&str>,
) -> Result<(Value, Option<Value>), String> {
    match key {
        KEY_USE_AI_CREDITS => {
            let enabled = match value {
                None => false,
                Some(v) => v
                    .as_bool()
                    .ok_or_else(|| format!("{key} takes a boolean value."))?,
            };
            Ok((json!({ KEY_USE_AI_CREDITS: enabled }), Some(json!(enabled))))
        }
        KEY_QUEUED_DELIVERY => {
            let (normalized, wire) = match value {
                None => (DELIVERY_NEXT_INVOCATION, DELIVERY_NEXT_INVOCATION_WIRE),
                Some(v) => match v.as_str() {
                    Some(DELIVERY_NEXT_INVOCATION | DELIVERY_NEXT_INVOCATION_WIRE) => {
                        (DELIVERY_NEXT_INVOCATION, DELIVERY_NEXT_INVOCATION_WIRE)
                    }
                    Some(DELIVERY_WHEN_IDLE | DELIVERY_WHEN_IDLE_WIRE) => {
                        (DELIVERY_WHEN_IDLE, DELIVERY_WHEN_IDLE_WIRE)
                    }
                    _ => {
                        return Err(format!(
                            "{key} takes one of: {DELIVERY_NEXT_INVOCATION}, {DELIVERY_WHEN_IDLE}."
                        ));
                    }
                },
            };
            Ok((
                json!({ KEY_QUEUED_DELIVERY: wire }),
                Some(json!(normalized)),
            ))
        }
        KEY_ARTIFACT_REVIEW_MODE => {
            let (normalized, wire) = match value {
                None => (ARTIFACT_REVIEW_AUTO, ARTIFACT_REVIEW_AUTO_WIRE),
                Some(v) => match v.as_str() {
                    Some(ARTIFACT_REVIEW_ALWAYS | ARTIFACT_REVIEW_ALWAYS_WIRE) => {
                        (ARTIFACT_REVIEW_ALWAYS, ARTIFACT_REVIEW_ALWAYS_WIRE)
                    }
                    Some(ARTIFACT_REVIEW_AUTO | ARTIFACT_REVIEW_AUTO_WIRE) => {
                        (ARTIFACT_REVIEW_AUTO, ARTIFACT_REVIEW_AUTO_WIRE)
                    }
                    Some(ARTIFACT_REVIEW_TURBO | ARTIFACT_REVIEW_TURBO_WIRE) => {
                        (ARTIFACT_REVIEW_TURBO, ARTIFACT_REVIEW_TURBO_WIRE)
                    }
                    _ => {
                        return Err(format!(
                            "{key} takes one of: {ARTIFACT_REVIEW_ALWAYS}, {ARTIFACT_REVIEW_AUTO}, {ARTIFACT_REVIEW_TURBO}."
                        ));
                    }
                },
            };
            Ok((
                json!({ KEY_ARTIFACT_REVIEW_MODE: wire }),
                Some(json!(normalized)),
            ))
        }
        KEY_SANDBOX_PROXY => match value {
            None => Ok((
                json!({
                    KEY_SANDBOX_PROXY: {
                        "http": {
                            "address": "",
                            "certFile": "",
                            "username": "",
                            "password": "",
                        }
                    }
                }),
                None,
            )),
            Some(v) => {
                let obj = v.as_object().ok_or_else(|| {
                    "sandboxProxy takes an object with address and certFile, or null to clear."
                        .to_owned()
                })?;
                for field_name in obj.keys() {
                    if !matches!(field_name.as_str(), "address" | "certFile") {
                        return Err(format!(
                            "sandboxProxy accepts only address and certFile (rejected {field_name})."
                        ));
                    }
                }
                let address = obj
                    .get("address")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| {
                        !s.is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control)
                    })
                    .ok_or_else(|| {
                        "sandboxProxy.address must be a non-empty http:// or https:// URL."
                            .to_owned()
                    })?;
                let parsed = reqwest::Url::parse(address).map_err(|_| {
                    "sandboxProxy.address must be a valid http:// or https:// URL.".to_owned()
                })?;
                if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
                    return Err(
                        "sandboxProxy.address must be an http:// or https:// URL with a host."
                            .to_owned(),
                    );
                }
                if !parsed.username().is_empty() || parsed.password().is_some() {
                    return Err("sandboxProxy.address must not embed proxy credentials.".to_owned());
                }
                let cert_file = obj
                    .get("certFile")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| {
                        !s.is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control)
                    })
                    .ok_or_else(|| {
                        "sandboxProxy.certFile must be a non-empty certificate file path."
                            .to_owned()
                    })?;
                let mut http = serde_json::Map::new();
                http.insert("address".into(), json!(address));
                http.insert("certFile".into(), json!(cert_file));
                if previous_proxy_address != Some(address) {
                    http.insert("username".into(), json!(""));
                    http.insert("password".into(), json!(""));
                }
                Ok((
                    json!({
                        KEY_SANDBOX_PROXY: {
                            "http": http
                        }
                    }),
                    Some(json!({
                        "address": address,
                        "certFile": cert_file,
                    })),
                ))
            }
        },
        _ => Err(format!("{key} cannot be written here.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credits_parses_google_one_ai_and_never_fabricates_zero_when_absent() {
        let with_credits = json!({
            "userStatus": {
                "userTier": {
                    "name": "Google AI Ultra",
                    "availableCredits": [
                        {
                            "creditType": "GOOGLE_ONE_AI",
                            "creditAmount": "2450",
                            "minimumCreditAmountForUsage": "50"
                        }
                    ]
                }
            }
        });
        let parsed = credits_from_status(&with_credits);
        assert!(parsed.available);
        assert_eq!(parsed.credit_type.as_deref(), Some("GOOGLE_ONE_AI"));
        assert_eq!(parsed.balance, Some(2450));
        assert_eq!(parsed.minimum_for_usage, Some(50));
        assert_eq!(parsed.plan_name.as_deref(), Some("Google AI Ultra"));

        let free_tier = json!({
            "userStatus": {
                "userTier": {
                    "id": "free-tier",
                    "name": "Antigravity Starter Quota"
                },
                "planStatus": {
                    "availablePromptCredits": 500,
                    "availableFlowCredits": 100
                }
            }
        });
        let parsed_free = credits_from_status(&free_tier);
        assert!(!parsed_free.available);
        assert_eq!(parsed_free.balance, None);
        assert_eq!(
            parsed_free.plan_name.as_deref(),
            Some("Antigravity Starter Quota")
        );
    }

    #[test]
    fn write_validation_checks_types_and_rejects_credentials() {
        let (patch, expected) =
            build_write_patch(KEY_USE_AI_CREDITS, Some(&json!(true)), None).unwrap();
        assert_eq!(patch, json!({"useAiCredits": true}));
        assert_eq!(expected, Some(json!(true)));
        assert!(build_write_patch(KEY_USE_AI_CREDITS, Some(&json!("yes")), None).is_err());

        let (patch, expected) =
            build_write_patch(KEY_QUEUED_DELIVERY, Some(&json!("when_idle")), None).unwrap();
        assert_eq!(
            patch,
            json!({"queuedMessageDeliveryStrategy": "MESSAGE_DELIVERY_STRATEGY_WHEN_IDLE"})
        );
        assert_eq!(expected, Some(json!("when_idle")));
        assert!(build_write_patch(KEY_QUEUED_DELIVERY, Some(&json!("interrupt")), None).is_err());

        let (patch, expected) = build_write_patch(
            KEY_SANDBOX_PROXY,
            Some(&json!({"address": "http://127.0.0.1:8080", "certFile": "/etc/ssl/ca.pem"})),
            None,
        )
        .unwrap();
        assert_eq!(
            patch,
            json!({"sandboxProxy": {"http": {"address": "http://127.0.0.1:8080", "certFile": "/etc/ssl/ca.pem", "username": "", "password": ""}}})
        );
        assert_eq!(
            expected,
            Some(json!({"address": "http://127.0.0.1:8080", "certFile": "/etc/ssl/ca.pem"}))
        );
        // Updating certFile without changing the address preserves existing credentials.
        let (same_addr_patch, _) = build_write_patch(
            KEY_SANDBOX_PROXY,
            Some(&json!({"address": "http://127.0.0.1:8080", "certFile": "/etc/ssl/other.pem"})),
            Some("http://127.0.0.1:8080"),
        )
        .unwrap();
        assert_eq!(
            same_addr_patch,
            json!({"sandboxProxy": {"http": {"address": "http://127.0.0.1:8080", "certFile": "/etc/ssl/other.pem"}}})
        );
        // Changing address clears old username and password so they never follow the new address.
        let (new_addr_patch, _) = build_write_patch(
            KEY_SANDBOX_PROXY,
            Some(&json!({"address": "http://127.0.0.1:8899", "certFile": "/etc/ssl/ca.pem"})),
            Some("http://127.0.0.1:8080"),
        )
        .unwrap();
        assert_eq!(
            new_addr_patch,
            json!({"sandboxProxy": {"http": {"address": "http://127.0.0.1:8899", "certFile": "/etc/ssl/ca.pem", "username": "", "password": ""}}})
        );
        // Reject embedded URL credentials or password fields.
        assert!(
            build_write_patch(
                KEY_SANDBOX_PROXY,
                Some(&json!({"address": "http://user:pass@127.0.0.1:8080", "certFile": "/ca.pem"})),
                None,
            )
            .is_err()
        );
        assert!(
            build_write_patch(
                KEY_SANDBOX_PROXY,
                Some(&json!({"address": "http://127.0.0.1:8080", "certFile": "/ca.pem", "password": "secret"})),
                None,
            )
            .is_err()
        );
        // Clearing writes empty strings so JetboxWriteState overwrites the nested http object.
        let (clear_patch, clear_expected) =
            build_write_patch(KEY_SANDBOX_PROXY, None, Some("http://127.0.0.1:8080")).unwrap();
        assert_eq!(
            clear_patch,
            json!({"sandboxProxy": {"http": {"address": "", "certFile": "", "username": "", "password": ""}}})
        );
        assert_eq!(clear_expected, None);
    }

    #[test]
    fn turn_settings_reads_live_values_without_stale_cache() {
        let off = turn_settings_from_user_settings(&json!({
            "useAiCredits": false,
            "artifactReviewMode": "ARTIFACT_REVIEW_MODE_ALWAYS",
            "queuedMessageDeliveryStrategy": "MESSAGE_DELIVERY_STRATEGY_WHEN_IDLE"
        }));
        assert!(!off.use_ai_credits);
        assert_eq!(
            off.artifact_review_mode,
            Some("ARTIFACT_REVIEW_MODE_ALWAYS")
        );
        assert_eq!(
            off.queued_delivery_strategy,
            "MESSAGE_DELIVERY_STRATEGY_WHEN_IDLE"
        );
    }

    #[test]
    fn sanitized_proxy_and_cli_source_never_echo_secrets() {
        let raw = json!({
            "useAiCredits": true,
            "queuedMessageDeliveryStrategy": "MESSAGE_DELIVERY_STRATEGY_WHEN_IDLE",
            "sandboxProxy": {
                "http": {
                    "address": "http://127.0.0.1:8888",
                    "certFile": "/tmp/ca.pem",
                    "username": "alice",
                    "password": "PRIVATE_PROXY_PASSWORD"
                }
            }
        });
        let eff = effective_values(&raw);
        let serialized = serde_json::to_string(&eff).unwrap();
        assert!(!serialized.contains("PRIVATE_PROXY_PASSWORD"));
        assert!(!serialized.contains("alice"));
        assert_eq!(
            eff.get(KEY_SANDBOX_PROXY),
            Some(&json!({"address": "http://127.0.0.1:8888", "certFile": "/tmp/ca.pem"}))
        );

        let dir = tempfile::tempdir().unwrap();
        let config_folder = dir.path().join(".gemini").join("config");
        let cli_dir = dir.path().join(".gemini").join("antigravity-cli");
        fs::create_dir_all(&config_folder).unwrap();
        fs::create_dir_all(&cli_dir).unwrap();
        fs::write(
            cli_dir.join("settings.json"),
            json!({
                "allowNonWorkspaceAccess": true,
                "enableTerminalSandbox": false,
                "useG1Credits": true,
                "queuedMessages": "steer",
                "apiKey": "PRIVATE_GEMINI_KEY",
                "sandboxProxy": {
                    "http": {
                        "address": "http://127.0.0.1:9000",
                        "certFile": "/tmp/cli-ca.pem",
                        "password": "PRIVATE_CLI_PASSWORD"
                    }
                }
            })
            .to_string(),
        )
        .unwrap();
        let cli = cli_settings_source(&config_folder).unwrap();
        assert_eq!(cli.scope, "cli_settings");
        assert!(!cli.writable);
        let cli_json = serde_json::to_string(&cli.values).unwrap();
        assert!(!cli_json.contains("PRIVATE_GEMINI_KEY"));
        assert!(!cli_json.contains("PRIVATE_CLI_PASSWORD"));
        assert_eq!(
            cli.values.get("allowNonWorkspaceAccess"),
            Some(&json!(true))
        );
        assert_eq!(cli.values.get("useG1Credits"), Some(&json!(true)));
    }
}
