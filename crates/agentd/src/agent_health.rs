pub(crate) mod claude_usage;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use synchord_protocol::{
    AgentAuthState, AgentHealth, AgentKind, AgentQuotaWindow, RpcTransportError, connect_rpc,
    connect_rpc_allow_missing_version,
};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::time::timeout;

use crate::agent_registry::{launch_for, resolve_executable};
use crate::process_tree::ProcessTree;

const HEALTH_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_HEALTH_OUTPUT: usize = 64 * 1024;

/// Every Agent's account and allowance, or only `only`'s, in the fixed order.
/// `root` is the durable state directory, which keeps Muse Code's last
/// allowance reading.
pub async fn check_agents_health(only: Option<&[AgentKind]>, root: PathBuf) -> Vec<AgentHealth> {
    let kinds = [
        AgentKind::Grok,
        AgentKind::Muse,
        AgentKind::Codex,
        AgentKind::Claude,
        AgentKind::Antigravity,
    ]
    .into_iter()
    .filter(|kind| only.is_none_or(|only| only.contains(kind)));
    // Side by side, as before: each is bounded by its own timeouts.
    let checks: Vec<_> = kinds
        .map(|kind| (kind, tokio::spawn(check_agent(kind, root.clone()))))
        .collect();
    let mut agents = Vec::with_capacity(checks.len());
    for (kind, check) in checks {
        agents.push(check.await.unwrap_or_else(|_| {
            health(
                kind,
                false,
                AgentAuthState::Unknown,
                None,
                None,
                "The check stopped before it answered.",
            )
        }));
    }
    for agent in &mut agents {
        agent.actions = crate::agent_auth::actions_for(agent.id, agent.available, agent.auth);
        if agent.id == AgentKind::Muse {
            let supported = match resolve_executable(&launch_for(agent.id).command) {
                Some(path) => crate::agent_auth::muse_browser_login_supported(&path).await,
                None => false,
            };
            if !supported {
                agent.actions.clear();
            }
        }
    }
    if let Some(card) = agents.iter().find(|agent| agent.id == AgentKind::Muse) {
        keep_muse_card(&root, card);
    }
    agents
}

/// The last Muse Code card a check made under each state folder, and the
/// tier of the reading it showed. A newer reading a conversation keeps is
/// announced on it (`announce_muse_reading`): the account is the check's,
/// read once, not again at every turn's end.
struct KeptMuseCard {
    card: AgentHealth,
    tier: Option<String>,
}

static KEPT_MUSE_CARDS: Mutex<Option<HashMap<PathBuf, KeptMuseCard>>> = Mutex::new(None);

fn keep_muse_card(root: &Path, card: &AgentHealth) {
    let shown = crate::muse_allowance::last(root)
        .filter(|reading| card.quotas_observed_at_ms == Some(reading.observed_at_ms));
    KEPT_MUSE_CARDS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_with(HashMap::new)
        .insert(
            root.to_path_buf(),
            KeptMuseCard {
                card: card.clone(),
                tier: shown.and_then(|reading| reading.tier().map(str::to_owned)),
            },
        );
}

/// Muse Code's card with the newest kept reading in place of the one its
/// check showed, as that check would show it: none while signed out, the
/// windows as of now, the plan named again only when the reading's tier is
/// another one. Nothing before a check, which alone reads the account.
fn muse_card_with_newest_reading(root: &Path) -> Option<AgentHealth> {
    let mut cards = KEPT_MUSE_CARDS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let kept = cards.as_mut()?.get_mut(root)?;
    if kept.card.auth == AgentAuthState::SignedOut {
        return None;
    }
    let reading = crate::muse_allowance::last(root)?;
    let mut card = kept.card.clone();
    card.quotas = reading.windows(crate::muse_allowance::now_ms());
    card.quotas_observed_at_ms = Some(reading.observed_at_ms);
    if reading.tier() != kept.tier.as_deref() {
        card.subscription = reading.plan().map(str::to_owned);
    }
    kept.card = card.clone();
    kept.tier = reading.tier().map(str::to_owned);
    Some(card)
}

/// `agent.health` with Muse Code's card, once a conversation has kept a
/// newer reading. Nothing is sent before this service has checked Muse Code
/// (`muse_card_with_newest_reading`).
pub(crate) async fn announce_muse_reading(desktop: &synchord_protocol::RpcClient, root: &Path) {
    let (Some(service_id), Some(health)) = (
        crate::service_identity::service_id(),
        muse_card_with_newest_reading(root),
    ) else {
        return;
    };
    let notification = synchord_protocol::AgentHealthNotification { service_id, health };
    if let Ok(params) = serde_json::to_value(notification) {
        let _ = desktop.notify("agent.health", params).await;
    }
}

async fn check_agent(kind: AgentKind, root: PathBuf) -> AgentHealth {
    if kind == AgentKind::Antigravity {
        return crate::antigravity_server::health().await;
    }
    let launch = launch_for(kind);
    let Some(path) = resolve_executable(&launch.command) else {
        return health(
            kind,
            false,
            AgentAuthState::Unknown,
            None,
            None,
            "Executable not found on the current Agent path.",
        );
    };

    match kind {
        AgentKind::Codex => check_codex(kind, &path).await,
        AgentKind::Claude => check_claude(kind, &path).await,
        AgentKind::Grok => check_grok(kind, &path).await,
        AgentKind::Antigravity => unreachable!("desktop server checked separately"),
        AgentKind::Muse => check_muse(&path, &root).await,
    }
}

/// Muse Code's account over MSP, and its last allowance reading.
///
/// `account/read` says which credential Muse uses -- a Meta account sign-in,
/// `META_API_KEY`, a key stored with `muse auth set`, or none -- and makes no
/// model call. Muse 1.4.6 answers it only to a client that opts into its
/// experimental methods (`account/read` refuses -32601
/// `experimentalRequired` otherwise; measured 2026-10-13 in an isolated
/// home). Only a sign-in's label is shown, and only as the public email
/// `AgentHealth.account` carries for every Agent; key labels never are.
///
/// Muse reports its plan windows with a model call (`usage/changed`), and
/// a host that has made none answers `usage/read` with `{}` (measured again
/// on 1.4.24). That host can still mint a fresh reading without
/// a model call: `usage/refresh` (experimental) answered in under a second
/// with the current windows and the plan's display name. A host with no
/// Meta-account sign-in refuses it, and an older Muse does not serve it;
/// either way the allowance shown falls back to the last reading any Muse
/// conversation received, with its time (`muse_allowance`).
async fn check_muse(path: &Path, root: &Path) -> AgentHealth {
    let checked = read_muse_account(path).await;
    // A fresh mint names the plan itself, including tiers no reading here
    // has been measured against (`muse_allowance::plan_name`).
    let tier_name = match &checked {
        Ok((_, _, name)) => name.clone(),
        Err(_) => None,
    };
    let mut result = match checked {
        Ok((Some(account), usage, _)) => {
            if let Some(usage) = usage {
                crate::muse_allowance::record(root, &usage);
            }
            let (result, credential) = parse_muse_account(&account);
            if let Some(credential) = credential {
                crate::muse_allowance::note_credential(root, &credential);
            }
            result
        }
        Ok((None, _, _)) => muse_unreported(
            "This Muse Code version does not report its account to Synchord (MSP account/read).",
        ),
        Err(failure) => muse_unreported(match failure {
            ProbeFailure::TimedOut => "The Muse Code account check timed out.",
            ProbeFailure::Oversized | ProbeFailure::Failed => {
                "The Muse Code account check did not answer."
            }
        }),
    };
    if result.auth != AgentAuthState::SignedOut
        && let Some(reading) = crate::muse_allowance::last(root)
    {
        result.quotas = reading.windows(crate::muse_allowance::now_ms());
        result.quotas_observed_at_ms = Some(reading.observed_at_ms);
        // The plan the reading was made under, where its tier has a name.
        result.subscription = reading.plan().map(str::to_owned);
    }
    if tier_name.is_some() {
        result.subscription = tier_name;
    }
    result
}

/// What is known without Muse's own account answer: only whether
/// `META_API_KEY`, which Muse takes before any other credential, is set.
fn muse_unreported(detail: &str) -> AgentHealth {
    health(
        AgentKind::Muse,
        true,
        AgentAuthState::Unknown,
        crate::muse_cli::muse_has_api_key_override().then_some("META_API_KEY"),
        None,
        detail,
    )
}

/// `account/read`'s answer as the card shows it, and the credential it names
/// for `muse_allowance`. Muse's credential order is `META_API_KEY`, then a
/// stored key, then a Meta account sign-in (dev.meta.ai/docs/muse-code/auth).
fn parse_muse_account(account: &Value) -> (AgentHealth, Option<String>) {
    let state = account.get("state").and_then(Value::as_str).unwrap_or("");
    let label = account.get("label").and_then(Value::as_str);
    let required = account.get("credentialRequired").and_then(Value::as_bool);
    let signed_in = |method: &str, detail: &str| {
        let mut card = health(
            AgentKind::Muse,
            true,
            AgentAuthState::SignedIn,
            Some(method),
            None,
            detail,
        );
        // Only a Meta sign-in's label is a public identity, and only when
        // it is an email; a key's label is never shown (measured 1.4.6:
        // `accountLogin` carries an email label, key lanes carry names).
        if state == "accountLogin" {
            card.account = label
                .filter(|label| label.contains('@'))
                .and_then(|label| account_email(&Value::String(label.to_owned())));
        }
        (card, Some(crate::muse_allowance::credential(state, label)))
    };
    match state {
        "accountLogin" => signed_in("Meta account", "Muse Code reports a Meta account sign-in."),
        "envKey" => signed_in(
            "META_API_KEY",
            "Muse Code uses the API key in META_API_KEY, which it takes before a stored key or a Meta account sign-in.",
        ),
        "apiKey" => signed_in(
            "Stored API key",
            "Muse Code uses an API key stored with `muse auth set`, which it takes before a Meta account sign-in.",
        ),
        "loggedOut" if required == Some(false) => signed_in(
            "No sign-in needed",
            "Muse Code reports that its provider needs no credential.",
        ),
        "loggedOut" => (
            health(
                AgentKind::Muse,
                true,
                AgentAuthState::SignedOut,
                None,
                None,
                "Muse Code reports that sign-in is required.",
            ),
            None,
        ),
        _ => (
            health(
                AgentKind::Muse,
                true,
                AgentAuthState::Unknown,
                None,
                None,
                "Muse Code reports a credential Synchord does not know.",
            ),
            None,
        ),
    }
}

/// `usage/refresh`'s answer as a kept reading and a plan name: the `usage`
/// member is the `usage/read` shape, and `tierName` is the mint's own name
/// for the plan, shown only as a short line of plain text.
fn parse_muse_refresh(value: &Value) -> (Option<Value>, Option<String>) {
    let usage = value
        .get("usage")
        .filter(|usage| usage.is_object())
        .cloned();
    let tier_name = value
        .get("tierName")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty() && name.len() <= 128 && !name.chars().any(char::is_control))
        .map(str::to_owned);
    (usage, tier_name)
}

/// `account/read` and a fresh allowance from a `muse serve` of its own,
/// closed after. The account is absent when this Muse does not answer
/// `account/read`; the usage when neither a mint nor a past observation
/// exists, with the mint's plan name beside it where one was minted.
async fn read_muse_account(
    path: &Path,
) -> Result<(Option<Value>, Option<Value>, Option<String>), ProbeFailure> {
    let mut child = ProcessTree::spawn(
        Command::new(path)
            .arg("serve")
            .env("MUSE_NO_AUTO_UPDATE", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
    )
    .map_err(|_| ProbeFailure::Failed)?;
    let stdin = child.stdin().ok_or(ProbeFailure::Failed)?;
    let stdout = child.stdout().ok_or(ProbeFailure::Failed)?;
    let (rpc, mut inbox) = connect_rpc(stdout, stdin);
    tokio::spawn(async move { while inbox.recv().await.is_some() {} });
    let result = timeout(HEALTH_TIMEOUT, async {
        // SS1.4.1: the client name is a machine identifier; a hyphen is refused.
        rpc.call(
            "initialize",
            json!({
                "clientInfo": {"name": "synchord", "version": env!("CARGO_PKG_VERSION")},
                "capabilities": {"experimentalApi": true}
            }),
        )
        .await
        .map_err(|_| ProbeFailure::Failed)?;
        rpc.notify("initialized", json!({}))
            .await
            .map_err(|_| ProbeFailure::Failed)?;
        // A refusal is a Muse without the method, or one that wants the
        // opt-in this sends; anything else is a check that did not answer.
        let account = match rpc.call("account/read", json!({})).await {
            Ok(account) => Some(account),
            Err(synchord_protocol::RpcTransportError::Remote { .. }) => None,
            Err(_) => return Err(ProbeFailure::Failed),
        };
        // A fresh mint first: it needs no model call (1.4.24).
        // Any refusal -- no Meta-account sign-in, a rate limit, an older
        // Muse without the method -- falls back to the host's last
        // observation, which a host that has made no model call omits.
        let (usage, tier_name) = match rpc.call("usage/refresh", json!({})).await {
            Ok(value) => parse_muse_refresh(&value),
            Err(_) => (None, None),
        };
        let usage = match usage {
            Some(usage) => Some(usage),
            None => rpc
                .call("usage/read", json!({}))
                .await
                .ok()
                .and_then(|value| value.get("usage").cloned()),
        };
        Ok((account, usage, tier_name))
    })
    .await
    .unwrap_or(Err(ProbeFailure::TimedOut));
    // Muse exits once its input closes; the group goes if it has not.
    rpc.close().await;
    if timeout(Duration::from_secs(2), child.wait()).await.is_err() {
        child.start_kill();
    }
    result
}

async fn check_codex(kind: AgentKind, path: &Path) -> AgentHealth {
    let (auth, quotas) = tokio::join!(
        bounded_output(path, &["login", "status"]),
        read_codex_health(path)
    );
    let mut result = match auth {
        Ok(output) => parse_codex_auth(kind, &output),
        Err(error) => probe_failure(kind, error),
    };
    if let Ok((account, limits)) = quotas {
        if result.auth == AgentAuthState::SignedIn {
            result.account = account.as_ref().and_then(codex_account_identity);
        }
        if let Some(limits) = limits {
            result.quotas = parse_codex_quotas(&limits);
            result.allowance_resets = parse_codex_resets(&limits);
            // The plan is named beside the windows; the login line names none.
            if result.subscription.is_none() {
                result.subscription = codex_plan(&limits);
            }
        }
    }
    result
}

/// The ChatGPT plan `account/rateLimits/read` names (`planType`), for the
/// ones known by name; anything else stays unsaid.
fn codex_plan(limits: &Value) -> Option<String> {
    let plan = match limits.pointer("/rateLimits/planType")?.as_str()? {
        "free" => "Free",
        "go" => "Go",
        "plus" => "Plus",
        "pro" => "Pro",
        "team" => "Team",
        "business" => "Business",
        "enterprise" => "Enterprise",
        "edu" => "Edu",
        _ => return None,
    };
    Some(format!("ChatGPT {plan}"))
}

async fn check_claude(kind: AgentKind, path: &Path) -> AgentHealth {
    let (auth, quotas) = tokio::join!(
        bounded_output(path, &["auth", "status", "--json"]),
        claude_usage::read(path)
    );
    let mut result = match auth {
        Ok(output) => parse_claude_auth(kind, &output),
        Err(error) => probe_failure(kind, error),
    };
    match quotas {
        Ok(value) => {
            result.quotas = parse_claude_quotas(&value);
            result.quotas_unavailable_reason =
                claude_usage::unavailable_reason(&value, &result.quotas);
        }
        Err(reason) => result.quotas_unavailable_reason = Some(reason),
    }
    result
}

enum GrokBilling {
    Reported(Value),
    AuthenticationRequired,
    /// 2.x runs on an API key or a model endpoint of the person's own, which
    /// has no plan's allowance.
    NoPlan,
    /// 2.x's plan and its window, from `_x.ai/account/usage`.
    Plan {
        name: Option<String>,
        window: AgentQuotaWindow,
    },
    /// 2.x has an account's usage of a kind not seen yet.
    NotRead,
    Unavailable,
}

/// 2.x has `_x.ai/account/usage` in place of `_x.ai/billing`: `kind` is
/// `modelEndpoint` with an API key or a model of the person's own, with no
/// sign-in it answers `-32000`, "Authentication required" (2.0.6), and with
/// an account it is `planUsage` (2.0.9 on 2026-12-03, signed in with Grok on
/// a Free plan: `plan: "Free"`, `period: null`, `usedPercent` 0.0 and 1.5
/// after one short prompt, `resetsAtMs`, `onDemand: {mode: "disabled"}`,
/// `partialFailure: null`).
fn grok_account_usage(answer: Result<Value, RpcTransportError>) -> GrokBilling {
    match answer {
        Ok(usage) => match usage.get("kind").and_then(Value::as_str) {
            Some("modelEndpoint" | "apiKey") => GrokBilling::NoPlan,
            Some("planUsage") => grok_plan_usage(&usage),
            Some(_) => GrokBilling::NotRead,
            None => GrokBilling::Unavailable,
        },
        Err(error) if grok_authentication_required(&error) => GrokBilling::AuthenticationRequired,
        Err(_) => GrokBilling::Unavailable,
    }
}

/// A plan's window on 2.x. `usedPercent` is out of 100. A share outside
/// that, or one beside a `partialFailure`, is unknown rather than 0%. The
/// period was `null` when measured, so the window is the account's, ending
/// at `resetsAtMs`.
fn grok_plan_usage(usage: &Value) -> GrokBilling {
    let (name, window) = grok_plan_window(usage);
    GrokBilling::Plan { name, window }
}

/// The plan's name and window from a `planUsage` answer, as the account
/// card and `/usage` both say them.
pub(crate) fn grok_plan_window(usage: &Value) -> (Option<String>, AgentQuotaWindow) {
    let whole = usage.get("partialFailure").is_none_or(Value::is_null);
    let used_percent = usage
        .get("usedPercent")
        .and_then(Value::as_f64)
        .filter(|share| whole && share.is_finite() && (0.0..=100.0).contains(share))
        .map(percent);
    (
        usage
            .get("plan")
            .and_then(Value::as_str)
            .and_then(grok_plan_name),
        AgentQuotaWindow {
            models: None,
            label: "Account limit".to_owned(),
            used_percent,
            remaining_percent: used_percent.map(|used| 100_u8.saturating_sub(used)),
            resets_at: usage
                .get("resetsAtMs")
                .and_then(Value::as_u64)
                .map(|millis| format!("Unix {}", millis / 1_000)),
        },
    )
}

/// The plan's name as 2.x says it ("Free"): a short name of letters and
/// figures, shown as it is.
fn grok_plan_name(plan: &str) -> Option<String> {
    let plan = plan.trim();
    (!plan.is_empty()
        && plan.len() <= 40
        && plan
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || " +-.()".contains(character)))
    .then(|| plan.to_owned())
}

fn method_not_found(error: &RpcTransportError) -> bool {
    matches!(error, RpcTransportError::Remote { code: -32601, .. })
}

async fn check_grok(kind: AgentKind, path: &Path) -> AgentHealth {
    let mut result = health(
        kind,
        true,
        AgentAuthState::Unknown,
        None,
        None,
        "Installed; billing is readable but this version has no separate auth-status surface.",
    );
    let (billing, auth_info) = read_grok_health(path).await;
    apply_grok_probe(&mut result, billing, auth_info.as_ref());
    result
}

/// `_x.ai/billing` and `_x.ai/auth/info` as the card shows them.
///
/// A body with a `config` is the signed-in reading (1.0.46 and later).
/// Windows 1.0.70 on 2026-11-15 answered billing with
/// `-32000 Authentication required` and `auth/info` with `email: null`,
/// while the card still said billing was readable. That refusal is signed
/// out. A probe that never answers is unknown, and does not claim a reading.
fn apply_grok_probe(result: &mut AgentHealth, billing: GrokBilling, info: Option<&Value>) {
    if let Some(info) = info {
        result.account = grok_account_identity(info);
        result.auth_method = grok_auth_method(info).map(str::to_owned);
    }
    match billing {
        GrokBilling::Reported(value) => {
            result.subscription = parse_grok_subscription(&value);
            result.quotas = parse_grok_quotas(&value);
            if !result.quotas.is_empty() {
                result.auth = AgentAuthState::SignedIn;
                let reported = result
                    .quotas
                    .iter()
                    .any(|window| window.used_percent.is_some());
                result.detail = if reported {
                    "Grok Build returned authenticated account billing.".to_owned()
                } else {
                    "Grok Build returned the billing period. This reading did not include the used share."
                        .to_owned()
                };
            }
        }
        GrokBilling::AuthenticationRequired
            if result.account.is_none() && result.auth_method.is_none() =>
        {
            result.auth = AgentAuthState::SignedOut;
            result.detail =
                "Grok Build requires authentication before it will return billing.".to_owned();
        }
        GrokBilling::AuthenticationRequired => {
            result.auth = AgentAuthState::SignedIn;
            result.detail = "Grok Build reported an account, but billing refused the request as unauthenticated.".to_owned();
        }
        GrokBilling::NoPlan => {
            result.auth = AgentAuthState::SignedIn;
            result.auth_method = Some("API key".to_owned());
            result.detail = "Grok Build uses an API key or a model endpoint of your own, which has no plan allowance to show.".to_owned();
        }
        GrokBilling::Plan { name, window } => {
            result.auth = AgentAuthState::SignedIn;
            result.subscription = name;
            result.detail = if window.used_percent.is_some() {
                "Grok Build returned the plan's usage.".to_owned()
            } else {
                "Grok Build returned the plan. This reading did not include the used share."
                    .to_owned()
            };
            result.quotas = vec![window];
        }
        GrokBilling::NotRead => {
            result.auth = AgentAuthState::SignedIn;
            result.detail = "Grok Build 2.x reported the account's usage. This version of Synchord cannot read it yet.".to_owned();
        }
        GrokBilling::Unavailable if info.is_none() => {
            result.detail = "Grok Build's account check did not answer.".to_owned();
        }
        GrokBilling::Unavailable if result.account.is_none() && result.auth_method.is_none() => {
            result.auth = AgentAuthState::SignedOut;
            result.detail = "Grok Build reported no signed-in account.".to_owned();
        }
        GrokBilling::Unavailable => {
            result.auth = AgentAuthState::SignedIn;
            result.detail = "Grok Build reported an account. Billing did not answer.".to_owned();
        }
    }
}

fn grok_authentication_required(error: &RpcTransportError) -> bool {
    let RpcTransportError::Remote { message, data, .. } = error else {
        return false;
    };
    let mut text = message.clone();
    if let Some(Value::String(extra)) = data {
        text.push(' ');
        text.push_str(extra);
    }
    let lower = text.to_ascii_lowercase();
    lower.contains("authentication required") || lower.contains("not authenticated")
}

#[derive(Clone, Copy)]
enum ProbeFailure {
    TimedOut,
    Oversized,
    Failed,
}

async fn bounded_output(path: &Path, args: &[&str]) -> Result<Vec<u8>, ProbeFailure> {
    let mut child = ProcessTree::spawn(
        Command::new(path)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    )
    .map_err(|_| ProbeFailure::Failed)?;
    let stdout = child.stdout().ok_or(ProbeFailure::Failed)?;
    let stderr = child.stderr().ok_or(ProbeFailure::Failed)?;
    let completed = timeout(HEALTH_TIMEOUT, async {
        let (status, stdout, stderr) = tokio::join!(
            child.wait(),
            read_bounded_stream(stdout),
            read_bounded_stream(stderr),
        );
        status.map_err(|_| ProbeFailure::Failed)?;
        Ok::<_, ProbeFailure>((stdout?, stderr?))
    })
    .await;
    let (mut stdout, stderr) = match completed {
        Ok(result) => result?,
        Err(_) => {
            child.start_kill();
            return Err(ProbeFailure::TimedOut);
        }
    };
    if stdout.len().saturating_add(stderr.len()) > MAX_HEALTH_OUTPUT {
        return Err(ProbeFailure::Oversized);
    }
    stdout.extend_from_slice(&stderr);
    Ok(stdout)
}

async fn read_bounded_stream(stream: impl AsyncRead + Unpin) -> Result<Vec<u8>, ProbeFailure> {
    let mut bytes = Vec::new();
    stream
        .take((MAX_HEALTH_OUTPUT + 1) as u64)
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| ProbeFailure::Failed)?;
    if bytes.len() > MAX_HEALTH_OUTPUT {
        return Err(ProbeFailure::Oversized);
    }
    Ok(bytes)
}

/// The rate-limit resets Codex says the account holds
/// (`rateLimitResetCredits`, 0.160.0): how many can be used now, and the rows
/// it lists of them -- `null` rows mean only the count is known. Absent from
/// the reading: not reported.
fn parse_codex_resets(limits: &Value) -> Option<synchord_protocol::AllowanceResets> {
    let summary = limits.get("rateLimitResetCredits")?;
    let available = summary.get("availableCount")?.as_u64()?;
    let said = |credit: &Value, key: &str| {
        credit
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    let resets = summary
        .get("credits")
        .and_then(Value::as_array)
        .map(|credits| {
            credits
                .iter()
                .filter(|credit| credit.get("status").and_then(Value::as_str) == Some("available"))
                .filter_map(|credit| {
                    Some(synchord_protocol::AllowanceReset {
                        id: credit.get("id")?.as_str()?.to_owned(),
                        title: said(credit, "title"),
                        description: said(credit, "description"),
                        expires_at_unix_ms: credit
                            .get("expiresAt")
                            .and_then(Value::as_u64)
                            .map(|seconds| seconds.saturating_mul(1000)),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Some(synchord_protocol::AllowanceResets {
        available: u32::try_from(available).unwrap_or(u32::MAX),
        resets,
    })
}

/// How long Codex has to answer a reset: it is not a health probe, and what
/// it spends is not to be asked for twice because the first answer was slow.
const RESET_TIMEOUT: Duration = Duration::from_secs(45);

/// Use one of the account's allowance resets. Only Codex has a call for it
/// (`account/rateLimitResetCredit/consume`). It spends what cannot be given
/// back, so nothing calls this but the person's own request.
pub async fn use_allowance_reset(
    agent: AgentKind,
    reset_id: Option<String>,
) -> Result<synchord_protocol::AllowanceResetOutcome, String> {
    if agent != AgentKind::Codex {
        return Err("This Agent's allowance cannot be reset from Synchord".into());
    }
    let path = resolve_executable(&launch_for(agent).command)
        .ok_or("Codex is not installed, so its allowance cannot be reset")?;
    let reply = codex_account_call(
        &path,
        "account/rateLimitResetCredit/consume",
        json!({"creditId": reset_id, "idempotencyKey": uuid::Uuid::new_v4().to_string()}),
        RESET_TIMEOUT,
    )
    .await
    .map_err(|failure| match failure {
        ProbeFailure::TimedOut => "Codex did not answer in time. Read the allowance again before trying once more: the reset may have been used".to_owned(),
        _ => "Codex could not be asked to use the reset".to_owned(),
    })?;
    codex_reset_outcome(&reply)
}

fn codex_reset_outcome(reply: &Value) -> Result<synchord_protocol::AllowanceResetOutcome, String> {
    use synchord_protocol::AllowanceResetOutcome as Outcome;
    match reply.get("outcome").and_then(Value::as_str) {
        Some("reset") => Ok(Outcome::Reset),
        Some("nothingToReset") => Ok(Outcome::NothingToReset),
        Some("noCredit") => Ok(Outcome::NoneAvailable),
        Some("alreadyRedeemed") => Ok(Outcome::AlreadyUsed),
        other => Err(format!(
            "Codex answered the reset in a way Synchord does not know ({}). Read the allowance again to see what happened",
            other.unwrap_or("nothing")
        )),
    }
}

#[cfg(test)]
async fn read_codex_quotas(path: &Path) -> Result<Value, ProbeFailure> {
    codex_account_call(path, "account/rateLimits/read", json!({}), HEALTH_TIMEOUT).await
}

async fn read_codex_health(path: &Path) -> Result<(Option<Value>, Option<Value>), ProbeFailure> {
    let mut values = codex_account_calls(
        path,
        &[
            ("account/read", json!({"refreshToken":false})),
            ("account/rateLimits/read", json!({})),
        ],
        HEALTH_TIMEOUT,
    )
    .await?;
    let quotas = values.pop().flatten();
    let account = values.pop().flatten();
    Ok((account, quotas))
}

/// Single health host, bounded calls, no account payload retained on disk.
async fn codex_account_call(
    path: &Path,
    method: &str,
    params: Value,
    within: Duration,
) -> Result<Value, ProbeFailure> {
    codex_account_calls(path, &[(method, params)], within)
        .await?
        .pop()
        .flatten()
        .ok_or(ProbeFailure::Failed)
}

async fn codex_account_calls(
    path: &Path,
    calls: &[(&str, Value)],
    within: Duration,
) -> Result<Vec<Option<Value>>, ProbeFailure> {
    let mut child = ProcessTree::spawn(
        Command::new(path)
            .args(["app-server", "--stdio"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
    )
    .map_err(|_| ProbeFailure::Failed)?;
    let (rpc, mut inbox) = connect_rpc_allow_missing_version(
        child.stdout().ok_or(ProbeFailure::Failed)?,
        child.stdin().ok_or(ProbeFailure::Failed)?,
    );
    tokio::spawn(async move { while inbox.recv().await.is_some() {} });
    let result=timeout(within,async {
        rpc.call("initialize",json!({"clientInfo":{"name":"synchord-health","title":"Synchord Health","version":env!("CARGO_PKG_VERSION")},"capabilities":{"experimentalApi":true,"requestAttestation":false}})).await.map_err(|_|ProbeFailure::Failed)?;
        rpc.notify("initialized",json!({})).await.map_err(|_|ProbeFailure::Failed)?;
        let mut values=Vec::new();
        for (method,params) in calls {
            match rpc.call(*method,params.clone()).await {
                Ok(value)=>values.push(Some(value)),
                Err(synchord_protocol::RpcTransportError::Remote{..})=>values.push(None),
                Err(_)=>return Err(ProbeFailure::Failed),
            }
        }
        Ok(values)
    }).await.unwrap_or(Err(ProbeFailure::TimedOut));
    rpc.close().await;
    if timeout(Duration::from_secs(2), child.wait()).await.is_err() {
        child.start_kill();
    }
    result
}

/// Billing and the account's public identity from one `grok agent
/// stdio` host. Neither call makes a model call; a refusal of one
/// leaves the other. An authentication refusal is kept, so the card
/// does not describe a failed probe as a reading.
async fn read_grok_health(path: &Path) -> (GrokBilling, Option<Value>) {
    let Some(mut child) = ProcessTree::spawn(
        Command::new(path)
            .args(["agent", "stdio"])
            .envs([crate::grok_update::no_self_update()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
    )
    .ok() else {
        return (GrokBilling::Unavailable, None);
    };
    let (Some(stdin), Some(stdout)) = (child.stdin(), child.stdout()) else {
        child.start_kill();
        return (GrokBilling::Unavailable, None);
    };
    let (rpc, mut inbox) = connect_rpc(stdout, stdin);
    tokio::spawn(async move { while inbox.recv().await.is_some() {} });
    let response = timeout(HEALTH_TIMEOUT, async {
        rpc.call(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {
                    "fs": {"readTextFile": false, "writeTextFile": false},
                    "terminal": false
                },
                "clientInfo": {"name": "Synchord Health", "version": env!("CARGO_PKG_VERSION")}
            }),
        )
        .await
        .ok()?;
        let billing = match rpc.call("_x.ai/billing", json!({})).await {
            Ok(value) => GrokBilling::Reported(value),
            Err(error) if grok_authentication_required(&error) => {
                GrokBilling::AuthenticationRequired
            }
            Err(error) if method_not_found(&error) => {
                grok_account_usage(rpc.call("_x.ai/account/usage", json!({})).await)
            }
            Err(_) => GrokBilling::Unavailable,
        };
        let info = rpc.call("_x.ai/auth/info", json!({})).await.ok();
        Some((billing, info))
    })
    .await
    .ok()
    .flatten();
    child.start_kill();
    match response {
        Some((billing, info)) => (billing, info),
        None => (GrokBilling::Unavailable, None),
    }
}

/// Grok's signed-in account as `_x.ai/auth/info` reports it (1.0.50):
/// only its `email`, and only when it is an email -- an API key or no
/// sign-in reports `email: null`, and no other identity field (name,
/// team, ids) is a public account here. Same validation as Muse's
/// and Codex's email.
fn grok_account_identity(info: &Value) -> Option<synchord_protocol::AgentAccountIdentity> {
    let info = info.get("result").unwrap_or(info);
    let email = info.get("email")?;
    if !email.as_str().is_some_and(|text| text.contains('@')) {
        return None;
    }
    account_email(email)
}

/// How Grok Build is signed in, from `_x.ai/auth/info`'s `methodId`: an API
/// key says so (`xai.api_key`, measured 1.0.50 in an isolated home), and an
/// account's sign-in reports an address beside whatever it calls its stored
/// token (`cached_token`). Anything else is not said.
fn grok_auth_method(info: &Value) -> Option<&'static str> {
    let info = info.get("result").unwrap_or(info);
    match info.get("methodId").and_then(Value::as_str) {
        Some(method) if method.ends_with("api_key") => Some("API key"),
        _ if info
            .get("email")
            .and_then(Value::as_str)
            .is_some_and(|email| email.contains('@')) =>
        {
            Some("SpaceXSI account")
        }
        _ => None,
    }
}

/// Codex's windows: the first (five hours on a subscription) and the second
/// (the week), each with what is used and its reset. Only
/// the first was read, and the week's was missing from the usage page (`account/rateLimits/read` that
/// day: primary 300 minutes, secondary 10080).
fn parse_codex_quotas(value: &Value) -> Vec<AgentQuotaWindow> {
    [
        ("primary", "Primary limit"),
        ("secondary", "Secondary limit"),
    ]
    .into_iter()
    .filter_map(|(key, unnamed)| {
        let window = value
            .pointer(&format!("/rateLimits/{key}"))
            .filter(|window| window.is_object())?;
        let used_percent = window
            .get("usedPercent")
            .and_then(Value::as_f64)
            .map(percent);
        Some(AgentQuotaWindow {
            models: None,
            label: window
                .get("windowDurationMins")
                .and_then(Value::as_u64)
                .map(window_label)
                .unwrap_or_else(|| unnamed.to_owned()),
            used_percent,
            remaining_percent: used_percent.map(|used| 100_u8.saturating_sub(used)),
            resets_at: window
                .get("resetsAt")
                .and_then(Value::as_u64)
                .map(|timestamp| format!("Unix {timestamp}")),
        })
    })
    .collect()
}

/// Claude Code's windows from `get_usage`: five hours and the week, the
/// week's own windows for a model where the plan has them (Opus, Sonnet, and
/// those the server names in `model_scoped`), and extra usage when it is on.
/// A window the answer leaves null is not one this account has.
pub(crate) fn parse_claude_quotas(value: &Value) -> Vec<AgentQuotaWindow> {
    if value.get("rate_limits_available").and_then(Value::as_bool) == Some(false) {
        return Vec::new();
    }
    let limits = value
        .get("rate_limits")
        .or_else(|| value.get("rateLimits"))
        .unwrap_or(&Value::Null);
    let window = |label: String, window: &Value, always: bool| {
        let window = window.as_object()?;
        let used_percent = window
            .get("utilization")
            .and_then(Value::as_f64)
            .filter(|value| value.is_finite() && (0.0..=100.0).contains(value))
            .map(percent);
        if !always && used_percent.is_none() {
            return None;
        }
        Some(AgentQuotaWindow {
            models: None,
            label,
            used_percent,
            remaining_percent: used_percent.map(|used| 100_u8.saturating_sub(used)),
            resets_at: ["resets_at", "resetsAt", "reset_at", "resetAt"]
                .iter()
                .find_map(|key| window.get(*key))
                .and_then(safe_reset_value),
        })
    };
    let named = |keys: [&str; 2]| keys.iter().find_map(|key| limits.get(*key));
    let mut windows: Vec<AgentQuotaWindow> = [
        ("Five hour", ["five_hour", "fiveHour"], true),
        ("Seven day", ["seven_day", "sevenDay"], true),
        (
            "Seven day · Opus",
            ["seven_day_opus", "sevenDayOpus"],
            false,
        ),
        (
            "Seven day · Sonnet",
            ["seven_day_sonnet", "sevenDaySonnet"],
            false,
        ),
    ]
    .into_iter()
    .filter_map(|(label, keys, always)| window(label.to_owned(), named(keys)?, always))
    .collect();
    for scoped in named(["model_scoped", "modelScoped"])
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(8)
    {
        let Some(name) = scoped
            .get("display_name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| {
                !name.is_empty()
                    && name.len() <= 40
                    && name
                        .chars()
                        .all(|c| c.is_alphanumeric() || " .-_".contains(c))
            })
        else {
            continue;
        };
        let label = format!("Seven day · {name}");
        if !windows.iter().any(|known| known.label == label)
            && let Some(row) = window(label, scoped, false)
        {
            windows.push(row);
        }
    }
    if let Some(extra) = named(["extra_usage", "extraUsage"])
        && extra.get("is_enabled").and_then(Value::as_bool) == Some(true)
        && let Some(row) = window("Extra usage".to_owned(), extra, false)
    {
        windows.push(row);
    }
    windows
}

/// The week's used share, when `_x.ai/billing` includes it.
///
/// Measured on Grok Build 1.0.46: `config.creditUsagePercent` is
/// a JSON number, 2.0 on that account. The sibling money fields use
/// `{val: n}`, so a percent in that shape is accepted too. A missing field,
/// a non-finite number, or a number outside 0–100 is unknown — never zero.
fn grok_credit_usage_percent(config: &Value) -> Option<u8> {
    let value = config.get("creditUsagePercent")?;
    let number = value
        .as_f64()
        .or_else(|| value.get("val").and_then(Value::as_f64))
        .filter(|number| number.is_finite() && (0.0..=100.0).contains(number))?;
    Some(percent(number))
}

/// A window by its length, in the words the other Agents' windows have:
/// Codex reports minutes, and its first window read "300 minute window"
/// beside Claude Code's "Five hour" (say five hours).
pub(crate) fn window_label(minutes: u64) -> String {
    match minutes {
        300 => "Five hour".to_owned(),
        10_080 => "Seven day".to_owned(),
        whole if whole > 0 && whole % 1_440 == 0 => format!("{} day", whole / 1_440),
        whole if whole > 0 && whole % 60 == 0 => format!("{} hour", whole / 60),
        other => format!("{other} minute"),
    }
}

/// The share of the period's allowance used, as the card and `/usage` say it.
///
/// The answer is proto3 JSON, which leaves out a plain field at its zero:
/// on 2026-10-10 the share was absent before that week's first use (the
/// card read "not provided", and the user asked why), then `2.0`, then
/// `10.0`, while the wrapped money fields were present at `{"val": 0}`. So
/// with the period named, an absent share is zero; a share that is present
/// and unusable, or an answer naming no period, stays unknown.
pub(crate) fn grok_used_share(config: &Value) -> Option<u8> {
    if config.get("creditUsagePercent").is_some() {
        return grok_credit_usage_percent(config);
    }
    config
        .pointer("/currentPeriod/type")
        .and_then(Value::as_str)
        .map(|_| 0)
}

fn parse_grok_quotas(value: &Value) -> Vec<AgentQuotaWindow> {
    let Some(config) = value.get("config") else {
        return Vec::new();
    };
    let used_percent = grok_used_share(config);
    let remaining_percent = used_percent.map(|used| 100_u8.saturating_sub(used));
    let period = config.get("currentPeriod").unwrap_or(&Value::Null);
    let label = match period.get("type").and_then(Value::as_str) {
        Some("USAGE_PERIOD_TYPE_WEEKLY") => "Weekly limit",
        Some("USAGE_PERIOD_TYPE_DAILY") => "Daily limit",
        _ => "Account limit",
    };
    vec![AgentQuotaWindow {
        models: None,
        label: label.to_owned(),
        used_percent,
        remaining_percent,
        resets_at: period
            .get("end")
            .and_then(Value::as_str)
            .and_then(safe_reset_label),
    }]
}

fn parse_grok_subscription(value: &Value) -> Option<String> {
    let config = value.get("config").unwrap_or(&Value::Null);
    let tier = value
        .get("subscription_tier")
        .or_else(|| value.get("subscriptionTier"))
        .or_else(|| config.get("subscription_tier"))
        .or_else(|| config.get("subscriptionTier"))
        .and_then(Value::as_str)?;
    match tier.to_ascii_lowercase().as_str() {
        "x_premium_plus" | "x premium+" => Some("X Premium+".to_owned()),
        "x_premium" | "x premium" => Some("X Premium".to_owned()),
        "x_basic" | "x basic" => Some("X Basic".to_owned()),
        "supergrok" => Some("SuperGrok".to_owned()),
        "supergrok_lite" => Some("SuperGrok Lite".to_owned()),
        "supergrok_plus" => Some("SuperGrok+".to_owned()),
        "supergrok_heavy" => Some("SuperGrok Heavy".to_owned()),
        _ => None,
    }
}

fn safe_reset_value(value: &Value) -> Option<String> {
    if let Some(timestamp) = value.as_u64() {
        return Some(format!("Unix {timestamp}"));
    }
    value.as_str().and_then(safe_reset_label)
}

fn percent(value: f64) -> u8 {
    value.round().clamp(0.0, 100.0) as u8
}

fn safe_reset_label(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (trimmed.len() <= 32
        && !trimmed.is_empty()
        && trimmed.chars().all(|character| {
            character.is_ascii_digit() || matches!(character, '-' | ':' | '.' | '+' | 'T' | 'Z')
        }))
    .then(|| trimmed.to_owned())
}

fn parse_codex_auth(kind: AgentKind, output: &[u8]) -> AgentHealth {
    let text = String::from_utf8_lossy(output).to_ascii_lowercase();
    if text.contains("not logged in") || text.contains("please log in") {
        return health(
            kind,
            true,
            AgentAuthState::SignedOut,
            None,
            None,
            "Codex reports that login is required.",
        );
    }
    if text.contains("logged in using chatgpt") {
        return health(
            kind,
            true,
            AgentAuthState::SignedIn,
            Some("ChatGPT"),
            None,
            "Codex reports a signed-in ChatGPT session.",
        );
    }
    if text.contains("logged in") {
        return health(
            kind,
            true,
            AgentAuthState::SignedIn,
            None,
            None,
            "Codex reports a signed-in session.",
        );
    }
    health(
        kind,
        true,
        AgentAuthState::Unknown,
        None,
        None,
        "Codex returned no recognized login status.",
    )
}

fn parse_claude_auth(kind: AgentKind, output: &[u8]) -> AgentHealth {
    let Ok(value) = serde_json::from_slice::<Value>(output) else {
        return health(
            kind,
            true,
            AgentAuthState::Unknown,
            None,
            None,
            "Claude Code returned an unreadable auth status.",
        );
    };
    let Some(logged_in) = value.get("loggedIn").and_then(Value::as_bool) else {
        return health(
            kind,
            true,
            AgentAuthState::Unknown,
            None,
            None,
            "Claude Code returned no recognized login status.",
        );
    };
    if !logged_in {
        return health(
            kind,
            true,
            AgentAuthState::SignedOut,
            None,
            None,
            "Claude Code reports that login is required.",
        );
    }

    let auth_method = value
        .get("authMethod")
        .and_then(Value::as_str)
        .and_then(safe_claude_auth_method);
    let subscription = value
        .get("subscriptionType")
        .and_then(Value::as_str)
        .and_then(safe_claude_subscription);
    let mut result = health(
        kind,
        true,
        AgentAuthState::SignedIn,
        auth_method,
        subscription,
        "Claude Code reports a signed-in session.",
    );
    result.account = account_email(&value["email"]);
    result
}

/// Only the explicit public email field; unknown identity is never inferred
/// from a credential, API-key fingerprint, quota label, or error message.
pub(crate) fn account_email(value: &Value) -> Option<synchord_protocol::AgentAccountIdentity> {
    let email = value.as_str()?.trim();
    if email.is_empty()
        || email.len() > 320
        || email.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    Some(synchord_protocol::AgentAccountIdentity {
        email: Some(email.to_owned()),
        display_name: None,
        id: None,
    })
}

fn codex_account_identity(value: &Value) -> Option<synchord_protocol::AgentAccountIdentity> {
    if value.pointer("/account/type").and_then(Value::as_str) != Some("chatgpt") {
        return None;
    }
    account_email(&value["account"]["email"])
}

fn safe_claude_auth_method(value: &str) -> Option<&'static str> {
    match value {
        "claude.ai" => Some("Claude account"),
        "api_key" => Some("API key"),
        "bedrock" => Some("Amazon Bedrock"),
        "vertex" => Some("Google Vertex AI"),
        _ => None,
    }
}

/// The plan by its whole name, as the other Agents' are given ("Pro" beside "ChatGPT Plus" read as half a name).
fn safe_claude_subscription(value: &str) -> Option<&'static str> {
    match value.to_ascii_lowercase().as_str() {
        "free" => Some("Claude Free"),
        "pro" => Some("Claude Pro"),
        "max" => Some("Claude Max"),
        "team" => Some("Claude Team"),
        "enterprise" => Some("Claude Enterprise"),
        "api" => Some("API"),
        _ => None,
    }
}

fn probe_failure(kind: AgentKind, failure: ProbeFailure) -> AgentHealth {
    let detail = match failure {
        ProbeFailure::TimedOut => "Auth status timed out; no login state was changed.",
        ProbeFailure::Oversized => "Auth status exceeded the safe output limit and was discarded.",
        ProbeFailure::Failed => "Auth status could not be started.",
    };
    health(kind, true, AgentAuthState::Unknown, None, None, detail)
}

fn health(
    id: AgentKind,
    available: bool,
    auth: AgentAuthState,
    auth_method: Option<&str>,
    subscription: Option<&str>,
    detail: &str,
) -> AgentHealth {
    AgentHealth {
        account: None,
        id,
        available,
        auth,
        auth_method: auth_method.map(str::to_owned),
        subscription: subscription.map(str::to_owned),
        quotas: Vec::new(),
        quotas_unavailable_reason: None,
        quotas_observed_at_ms: None,
        detail: detail.to_owned(),
        actions: Vec::new(),
        allowance_resets: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_public_current_email_is_projected_and_signed_out_clears_it() {
        let card=parse_claude_auth(AgentKind::Claude,br#"{"loggedIn":true,"email":" person@example.invalid ","authMethod":"claude.ai","refreshToken":"private-secret","accountId":"unverified-id"}"#);
        assert_eq!(
            card.account.as_ref().unwrap().email.as_deref(),
            Some("person@example.invalid")
        );
        assert_eq!(card.account.as_ref().unwrap().id, None);
        assert!(
            !serde_json::to_string(&card)
                .unwrap()
                .contains("private-secret")
        );
        assert_eq!(
            parse_claude_auth(
                AgentKind::Claude,
                br#"{"loggedIn":false,"email":"stale@example.invalid"}"#
            )
            .account,
            None
        );
        assert_eq!(
            parse_claude_auth(
                AgentKind::Claude,
                br#"{"email":"unverified@example.invalid"}"#
            )
            .account,
            None
        );
        for value in [
            json!(null),
            json!(0),
            json!(""),
            json!("  "),
            json!("a\nb@example.invalid"),
            json!("x".repeat(321)),
        ] {
            assert!(account_email(&value).is_none());
        }
    }

    /// The `usage/refresh` answer measured on 1.4.24: a mint's
    /// `usage` is the `usage/read` shape, and its plan name rides beside it.
    #[test]
    fn muse_refresh_yields_the_reading_and_the_plan_name() {
        let (usage, name) = parse_muse_refresh(&json!({
            "subscriptionActive": true,
            "tierName": "Muse Code Power Usage",
            "usage": {"observedAtMs": 1795495248219_u64, "tier": "27681631238169137",
                "weekly": {"resetsAtMs": 1795996800000_u64, "usedPercent": 46},
                "window": {"resetsAtMs": 1795513082000_u64, "usedPercent": 2, "windowDurationMins": 300}},
        }));
        assert_eq!(usage.unwrap()["window"]["usedPercent"], 2);
        assert_eq!(name.as_deref(), Some("Muse Code Power Usage"));
        // No usage object (a subscriber whose mint carried none, or a
        // pay-as-you-go login) is no reading, never zero use.
        assert_eq!(
            parse_muse_refresh(&json!({"subscriptionActive": true})),
            (None, None)
        );
        assert_eq!(
            parse_muse_refresh(&json!({"subscriptionActive": false, "usage": null})),
            (None, None)
        );
        // A name that is not one short plain line is not shown.
        assert_eq!(
            parse_muse_refresh(&json!({"tierName": "Power\nUsage"})),
            (None, None)
        );
        assert_eq!(
            parse_muse_refresh(&json!({"tierName": "x".repeat(129)})),
            (None, None)
        );
    }

    #[test]
    fn codex_reports_only_chatgpt_email_and_no_api_key_or_bedrock_identity() {
        assert_eq!(
            codex_account_identity(
                &json!({"account":{"type":"chatgpt","email":"person@example.invalid"}})
            )
            .unwrap()
            .email
            .as_deref(),
            Some("person@example.invalid")
        );
        for account in [
            json!(null),
            json!({"type":"apiKey","email":"stale@example.invalid","key":"private"}),
            json!({"type":"amazonBedrock","email":"stale@example.invalid"}),
            json!({"type":"chatgpt","email":null}),
        ] {
            assert!(codex_account_identity(&json!({"account":account})).is_none());
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn account_and_allowance_share_one_health_host_and_partial_failure_is_independent() {
        use crate::process_tree::testing::{codex_launcher, left_running, natives, stop};
        let (root, path) = codex_launcher(Some(include_str!(
            "../tests/fixtures/codex-health-account.py"
        )));
        let (account, quota) = read_codex_health(&path).await.ok().unwrap();
        assert_eq!(
            account.unwrap()["account"]["email"],
            "person@example.invalid"
        );
        assert!(
            quota.is_none(),
            "a missing quota method must not discard identity"
        );
        assert_eq!(natives(root.path()).len(), 1);
        let calls = std::fs::read_to_string(root.path().join("health-calls.jsonl")).unwrap();
        assert!(calls.contains("account/read"));
        assert!(calls.contains("account/rateLimits/read"));
        assert!(calls.contains("\"refreshToken\": false"));
        let running = left_running(root.path(), Duration::from_secs(5)).await;
        stop(&running);
        assert!(running.is_empty());
    }

    /// Codex's reading of an account's rate-limit resets, as 0.160.0 gave it
    /// (ids shortened): the ones that can
    /// be used now, with the Agent's own words and an expiry in milliseconds.
    #[test]
    fn codex_reports_the_resets_an_account_holds() {
        let limits = json!({
            "rateLimits": {"planType": "plus"},
            "rateLimitResetCredits": {"availableCount": 2, "credits": [
                {"id": "RateLimitResetCredit_40b2", "resetType": "codexRateLimits", "status": "available",
                 "grantedAt": 1791411457u64, "expiresAt": 1794003457u64,
                 "title": "Full reset (Weekly + 5 hr)", "description": " Thanks for using Codex! "},
                {"id": "RateLimitResetCredit_used", "resetType": "codexRateLimits", "status": "redeemed", "grantedAt": 1},
                {"id": "RateLimitResetCredit_bare", "resetType": "unknown", "status": "available", "grantedAt": 2,
                 "expiresAt": null, "title": null, "description": ""},
            ]},
        });
        let resets = parse_codex_resets(&limits).expect("reported");
        assert_eq!(resets.available, 2);
        assert_eq!(resets.resets.len(), 2, "one already used is not offered");
        assert_eq!(resets.resets[0].id, "RateLimitResetCredit_40b2");
        assert_eq!(
            resets.resets[0].title.as_deref(),
            Some("Full reset (Weekly + 5 hr)")
        );
        assert_eq!(
            resets.resets[0].description.as_deref(),
            Some("Thanks for using Codex!")
        );
        assert_eq!(resets.resets[0].expires_at_unix_ms, Some(1_794_003_457_000));
        assert_eq!(resets.resets[1].title, None);
        assert_eq!(resets.resets[1].description, None);
        assert_eq!(resets.resets[1].expires_at_unix_ms, None);
        // Only the count known; and not reported at all, which is not "none".
        let counted = parse_codex_resets(
            &json!({"rateLimitResetCredits": {"availableCount": 1, "credits": null}}),
        )
        .unwrap();
        assert_eq!((counted.available, counted.resets.len()), (1, 0));
        assert_eq!(parse_codex_resets(&json!({"rateLimits": {}})), None);
        assert_eq!(
            parse_codex_resets(&json!({"rateLimitResetCredits": null})),
            None
        );
    }

    /// What Codex says of an attempt is passed on in its own distinctions, and
    /// an answer Synchord does not know is not taken for a reset.
    #[test]
    fn a_reset_attempt_is_reported_as_codex_answered_it() {
        use synchord_protocol::AllowanceResetOutcome as Outcome;
        for (said, outcome) in [
            ("reset", Outcome::Reset),
            ("nothingToReset", Outcome::NothingToReset),
            ("noCredit", Outcome::NoneAvailable),
            ("alreadyRedeemed", Outcome::AlreadyUsed),
        ] {
            assert_eq!(codex_reset_outcome(&json!({"outcome": said})), Ok(outcome));
        }
        for unknown in [
            json!({"outcome": "queued"}),
            json!({}),
            json!({"outcome": null}),
        ] {
            assert!(codex_reset_outcome(&unknown).is_err(), "{unknown}");
        }
    }

    /// Reading Codex's allowance leaves no app-server behind: killing its
    /// npm launcher alone left the native process running until agentd exited.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn reading_codex_allowance_leaves_no_app_server_running() {
        use crate::process_tree::testing::{codex_launcher, left_running, natives, stop};
        let (root, launcher) = codex_launcher(None);
        let quotas = parse_codex_quotas(&read_codex_quotas(&launcher).await.ok().unwrap());
        assert_eq!(quotas[0].used_percent, Some(25));
        assert_eq!(natives(root.path()).len(), 1);
        let running = left_running(root.path(), Duration::from_secs(5)).await;
        stop(&running);
        assert!(running.is_empty(), "still running: {running:?}");
    }

    /// Muse names the credential it uses; the card says which kind, and a
    /// sign-in's email is its public account. A key's label never shows,
    /// and the allowance credential stays a hash of the label.
    #[test]
    fn muse_names_the_kind_of_credential_it_uses_and_its_sign_in_email() {
        let read = |account: Value| parse_muse_account(&account);
        let (card, credential) = read(json!({"credentialRequired": true,
            "state": "accountLogin", "label": "person@example.com"}));
        assert_eq!(card.auth, AgentAuthState::SignedIn);
        assert_eq!(card.auth_method.as_deref(), Some("Meta account"));
        assert_eq!(card.subscription, None);
        assert_eq!(
            card.account.as_ref().and_then(|who| who.email.as_deref()),
            Some("person@example.com")
        );
        assert!(!format!("{credential:?}").contains("example.com"));
        assert!(credential.is_some());

        // A sign-in label that is not an email is no identity at all.
        let (card, _) = read(json!({"credentialRequired": true,
            "state": "accountLogin", "label": "a display name"}));
        assert_eq!(card.account, None);

        let (card, _) =
            read(json!({"credentialRequired": true, "state": "envKey", "label": "META_API_KEY"}));
        assert_eq!(card.auth, AgentAuthState::SignedIn);
        assert_eq!(card.auth_method.as_deref(), Some("META_API_KEY"));
        assert_eq!(card.account, None);
        let (card, _) =
            read(json!({"credentialRequired": true, "state": "apiKey", "label": "stored key"}));
        assert_eq!(card.auth_method.as_deref(), Some("Stored API key"));
        assert_eq!(card.account, None);

        let (card, credential) = read(json!({"credentialRequired": true, "state": "loggedOut"}));
        assert_eq!(card.auth, AgentAuthState::SignedOut);
        assert_eq!((card.auth_method, credential), (None, None));
        let (card, _) = read(json!({"credentialRequired": false, "state": "loggedOut"}));
        assert_eq!(card.auth, AgentAuthState::SignedIn);
        assert_eq!(card.auth_method.as_deref(), Some("No sign-in needed"));

        let (card, credential) = read(json!({"credentialRequired": true, "state": "someNewLane"}));
        assert_eq!(card.auth, AgentAuthState::Unknown);
        assert!(!card.detail.contains("someNewLane"));
        assert_eq!(credential, None);
    }

    /// A `muse` answering the account check as `scenario` says, beside the
    /// `native.pids` it writes.
    #[cfg(target_os = "linux")]
    fn muse_stand_in(scenario: Value) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("muse");
        let script = include_str!("../tests/fixtures/muse-account.py")
            .replace("__SCENARIO__", &scenario.to_string());
        crate::process_tree::testing::executable(&path, &script);
        (dir, path)
    }

    /// The card shows Muse's sign-in and the last allowance a conversation
    /// received under it, with its time: not while signed out, and not
    /// under another account. Each check leaves no host running.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn muse_shows_its_sign_in_and_that_accounts_last_reading() {
        use crate::process_tree::testing::{left_running, natives, stop};
        let state = tempfile::tempdir().unwrap();
        let now = crate::muse_allowance::now_ms();
        let reading = |at: u64, used: u64| {
            json!({"observedAtMs": at, "tier": "27681393394859588",
                "window": {"usedPercent": used, "resetsAtMs": now + 3_600_000, "windowDurationMins": 300},
                "weekly": {"usedPercent": 12, "resetsAtMs": now + 86_400_000}})
        };
        let signed_in = |label: &str| json!({"credentialRequired": true, "state": "accountLogin", "label": label});
        let check = |scenario: Value| {
            let root = state.path().to_path_buf();
            async move {
                let (host, muse) = muse_stand_in(scenario);
                let card = check_muse(&muse, &root).await;
                assert_eq!(natives(host.path()).len(), 1, "one host per check");
                let running = left_running(host.path(), Duration::from_secs(5)).await;
                stop(&running);
                assert!(running.is_empty(), "still running: {running:?}");
                card
            }
        };

        // Before any conversation reported one, there is no reading at all.
        let card = check(json!({"account": signed_in("person@example.com")})).await;
        assert_eq!(card.auth, AgentAuthState::SignedIn);
        assert_eq!(card.auth_method.as_deref(), Some("Meta account"));
        assert!(card.quotas.is_empty());
        assert_eq!(card.quotas_observed_at_ms, None);

        // A conversation received one.
        crate::muse_allowance::record(state.path(), &reading(now - 60_000, 30));
        let card = check(json!({"account": signed_in("person@example.com")})).await;
        assert_eq!(card.quotas.len(), 2);
        assert_eq!(card.quotas[0].remaining_percent, Some(70));
        assert_eq!(card.quotas_observed_at_ms, Some(now - 60_000));
        // The sign-in email is the card's public account; the raw tier id
        // from the allowance record never reaches it.
        assert_eq!(
            card.account.as_ref().and_then(|who| who.email.as_deref()),
            Some("person@example.com")
        );
        assert!(!format!("{card:?}").contains("27681393394859588"));

        // Signed out, nothing is shown; signed in again, it is.
        let card =
            check(json!({"account": {"credentialRequired": true, "state": "loggedOut"}})).await;
        assert_eq!(card.auth, AgentAuthState::SignedOut);
        assert!(card.quotas.is_empty());
        let card = check(json!({"account": signed_in("person@example.com")})).await;
        assert_eq!(card.quotas_observed_at_ms, Some(now - 60_000));

        // Another account's card does not show it.
        let card = check(json!({"account": signed_in("other@example.com")})).await;
        assert_eq!(card.auth, AgentAuthState::SignedIn);
        assert!(card.quotas.is_empty());
        assert_eq!(card.quotas_observed_at_ms, None);

        // A host that has observed a reading gives it to the check.
        let card = check(json!({"account": signed_in("other@example.com"),
            "usage": reading(now - 1_000, 55)}))
        .await;
        assert_eq!(card.quotas[0].remaining_percent, Some(45));
        assert_eq!(card.quotas_observed_at_ms, Some(now - 1_000));

        // A Muse without `account/read` still shows the last reading.
        let card = check(json!({"account": null})).await;
        assert_eq!(card.auth, AgentAuthState::Unknown);
        assert!(card.detail.contains("account/read"), "{}", card.detail);
        assert_eq!(card.quotas_observed_at_ms, Some(now - 1_000));
    }

    /// A newer reading a conversation keeps goes on the card the last check
    /// made, as that check would show it: its windows and time, the plan
    /// named again only for another tier, and nothing while signed out or
    /// before a check.
    #[test]
    fn a_newer_reading_goes_on_the_last_checked_card() {
        const POWER: &str = "27681631238169137";
        let state = tempfile::tempdir().unwrap();
        let root = state.path();
        let now = crate::muse_allowance::now_ms();
        let reading = |at: u64, used: u64, tier: &str| {
            json!({"observedAtMs": at, "tier": tier,
                "window": {"usedPercent": used, "resetsAtMs": now + 3_600_000, "windowDurationMins": 300},
                "weekly": {"usedPercent": 12, "resetsAtMs": now + 86_400_000}})
        };
        assert!(crate::muse_allowance::record(
            root,
            &reading(now - 60_000, 30, POWER)
        ));
        assert_eq!(muse_card_with_newest_reading(root), None, "no check yet");

        let mut card = health(
            AgentKind::Muse,
            true,
            AgentAuthState::SignedIn,
            Some("Meta account"),
            Some("Muse Code Power Usage"),
            "Muse Code reports a Meta account sign-in.",
        );
        card.account = Some(synchord_protocol::AgentAccountIdentity {
            email: Some("person@example.com".to_owned()),
            display_name: None,
            id: None,
        });
        card.quotas = crate::muse_allowance::last(root).unwrap().windows(now);
        card.quotas_observed_at_ms = Some(now - 60_000);
        keep_muse_card(root, &card);

        // Not newer: the kept reading stays, and so does the card.
        assert!(!crate::muse_allowance::record(
            root,
            &reading(now - 60_000, 40, POWER)
        ));
        // The same plan, newer: its windows and time, the rest the check's.
        assert!(crate::muse_allowance::record(
            root,
            &reading(now - 1_000, 55, POWER)
        ));
        let announced = muse_card_with_newest_reading(root).unwrap();
        assert_eq!(announced.quotas[0].remaining_percent, Some(45));
        assert_eq!(announced.quotas_observed_at_ms, Some(now - 1_000));
        assert_eq!(
            announced.subscription.as_deref(),
            Some("Muse Code Power Usage")
        );
        assert_eq!(announced.account, card.account);
        assert_eq!(announced.detail, card.detail);
        assert!(!format!("{announced:?}").contains(POWER));

        // Another tier, not measured: no plan name rather than the old one.
        assert!(crate::muse_allowance::record(
            root,
            &reading(now - 500, 60, "1234567")
        ));
        let announced = muse_card_with_newest_reading(root).unwrap();
        assert_eq!(announced.subscription, None);
        assert_eq!(announced.quotas[0].remaining_percent, Some(40));

        // Another state folder's card is not this one's.
        let other = tempfile::tempdir().unwrap();
        assert!(crate::muse_allowance::record(
            other.path(),
            &reading(now, 10, POWER)
        ));
        assert_eq!(muse_card_with_newest_reading(other.path()), None);

        // A check that found Muse signed out showed no allowance.
        let signed_out = health(
            AgentKind::Muse,
            true,
            AgentAuthState::SignedOut,
            None,
            None,
            "Muse Code reports that sign-in is required.",
        );
        keep_muse_card(root, &signed_out);
        assert_eq!(muse_card_with_newest_reading(root), None);
    }

    #[test]
    fn claude_parser_whitelists_non_identity_fields_only() {
        let parsed = parse_claude_auth(
            AgentKind::Claude,
            br#"{"loggedIn":true,"authMethod":"claude.ai","subscriptionType":"pro","orgName":"person@example.com's Organization","accountId":"secret"}"#,
        );
        assert_eq!(parsed.auth, AgentAuthState::SignedIn);
        assert_eq!(parsed.auth_method.as_deref(), Some("Claude account"));
        assert_eq!(parsed.subscription.as_deref(), Some("Claude Pro"));
        assert!(!format!("{parsed:?}").contains("example.com"));
        assert!(!format!("{parsed:?}").contains("secret"));
    }

    #[test]
    fn grok_says_how_it_is_signed_in_and_nothing_else_of_the_account() {
        // An account's sign-in, as 1.0.50 answered on 2026-10-14.
        let account = json!({"result": {"methodId": "cached_token", "email": "person@example.com",
            "firstName": "A", "principalType": "User", "principalId": "secret", "teamId": "secret"}});
        assert_eq!(grok_auth_method(&account), Some("SpaceXSI account"));
        // An API key reports no address (the same version, in an isolated home).
        assert_eq!(
            grok_auth_method(&json!({"methodId": "xai.api_key", "email": null})),
            Some("API key")
        );
        // A method this does not know, with no address, is not named.
        assert_eq!(
            grok_auth_method(&json!({"methodId": "device_code", "email": null})),
            None
        );
        assert_eq!(grok_auth_method(&json!({})), None);
    }

    #[test]
    fn grok_authentication_required_is_signed_out_and_a_miss_is_not_a_reading() {
        let refusal = RpcTransportError::Remote {
            code: -32000,
            message: "Authentication required".to_owned(),
            data: Some(Value::String(
                "Authentication required to fetch billing data".to_owned(),
            )),
        };
        assert!(grok_authentication_required(&refusal));
        assert!(!grok_authentication_required(
            &RpcTransportError::ResponseDropped
        ));

        let mut card = health(
            AgentKind::Grok,
            true,
            AgentAuthState::Unknown,
            None,
            None,
            "Installed; billing is readable but this version has no separate auth-status surface.",
        );
        apply_grok_probe(
            &mut card,
            GrokBilling::AuthenticationRequired,
            Some(&json!({"email": null, "methodId": null, "firstName": "hidden"})),
        );
        assert_eq!(card.auth, AgentAuthState::SignedOut);
        assert!(card.quotas.is_empty());
        assert!(card.account.is_none());
        assert!(card.detail.contains("requires authentication"));
        assert!(!card.detail.contains("billing is readable"));
        assert!(!format!("{card:?}").contains("hidden"));

        let mut missed = health(
            AgentKind::Grok,
            true,
            AgentAuthState::Unknown,
            None,
            None,
            "Installed; billing is readable but this version has no separate auth-status surface.",
        );
        apply_grok_probe(&mut missed, GrokBilling::Unavailable, None);
        assert_eq!(missed.auth, AgentAuthState::Unknown);
        assert!(missed.detail.contains("did not answer"));
        assert!(!missed.detail.contains("billing is readable"));

        let mut signed_in = health(
            AgentKind::Grok,
            true,
            AgentAuthState::Unknown,
            None,
            None,
            "Installed; billing is readable but this version has no separate auth-status surface.",
        );
        apply_grok_probe(
            &mut signed_in,
            GrokBilling::Reported(json!({
                "config": {
                    "creditUsagePercent": 2.0,
                    "currentPeriod": {
                        "type": "USAGE_PERIOD_TYPE_WEEKLY",
                        "end": "2026-10-13T18:52:32.792759+00:00"
                    }
                },
                "subscription_tier": "SuperGrok"
            })),
            Some(&json!({"methodId": "cached_token", "email": "person@example.com"})),
        );
        assert_eq!(signed_in.auth, AgentAuthState::SignedIn);
        assert_eq!(signed_in.auth_method.as_deref(), Some("SpaceXSI account"));
        assert_eq!(
            signed_in
                .account
                .as_ref()
                .and_then(|who| who.email.as_deref()),
            Some("person@example.com")
        );
        assert_eq!(signed_in.subscription.as_deref(), Some("SuperGrok"));
        assert_eq!(signed_in.quotas[0].used_percent, Some(2));
        assert!(signed_in.detail.contains("authenticated account billing"));
    }

    /// `_x.ai/account/usage` as 2.0.6 answered it with no sign-in and with an
    /// API key, and as 2.0.9 answered it signed in on a Free plan, after one
    /// short prompt. A usage that cannot be read is signed in with no
    /// reading, never 0%.
    #[test]
    fn grok_2x_usage_says_who_pays_and_claims_no_reading() {
        let remote = |code, data: &str| RpcTransportError::Remote {
            code,
            message: "Authentication required".to_owned(),
            data: Some(Value::String(data.to_owned())),
        };
        assert!(method_not_found(&RpcTransportError::Remote {
            code: -32601,
            message: "Method not found".to_owned(),
            data: Some(json!("unknown ACP extension method: x.ai/billing")),
        }));
        assert!(!method_not_found(&remote(-32000, "noLogin")));
        let card = |answer| {
            let mut card = health(
                AgentKind::Grok,
                true,
                AgentAuthState::Unknown,
                None,
                None,
                "",
            );
            apply_grok_probe(
                &mut card,
                grok_account_usage(answer),
                Some(&json!({"email": null, "methodId": null})),
            );
            card
        };
        assert_eq!(
            card(Err(remote(-32000, "noLogin"))).auth,
            AgentAuthState::SignedOut
        );
        let key = card(Ok(json!({"kind": "modelEndpoint"})));
        assert_eq!(key.auth, AgentAuthState::SignedIn);
        assert_eq!(key.auth_method.as_deref(), Some("API key"));
        assert!(key.quotas.is_empty() && key.subscription.is_none());
        let measured = json!({
            "kind": "planUsage", "plan": "Free", "period": null, "usedPercent": 1.5,
            "resetsAtMs": 1_797_353_661_692_u64, "onDemand": {"mode": "disabled"},
            "partialFailure": null
        });
        let plan = card(Ok(measured.clone()));
        assert_eq!(plan.auth, AgentAuthState::SignedIn);
        assert_eq!(plan.subscription.as_deref(), Some("Free"));
        assert_eq!(plan.quotas.len(), 1);
        assert_eq!(plan.quotas[0].label, "Account limit");
        assert_eq!(plan.quotas[0].used_percent, Some(2));
        assert_eq!(plan.quotas[0].remaining_percent, Some(98));
        assert_eq!(plan.quotas[0].resets_at.as_deref(), Some("Unix 1797353661"));
        assert!(plan.detail.contains("plan's usage"));
        let mut unread = measured.clone();
        unread["partialFailure"] = json!({"reason": "unavailable"});
        unread["plan"] = json!("<script>");
        let unread = card(Ok(unread));
        assert_eq!(unread.auth, AgentAuthState::SignedIn);
        assert_eq!(unread.subscription, None);
        assert_eq!(unread.quotas[0].used_percent, None);
        assert_eq!(unread.quotas[0].remaining_percent, None);
        assert!(unread.detail.contains("did not include the used share"));
        for wrong in [json!(-1.0), json!(101.0), json!("17"), json!(null)] {
            let mut usage = measured.clone();
            usage["usedPercent"] = wrong;
            assert_eq!(card(Ok(usage)).quotas[0].used_percent, None);
        }
        let other = card(Ok(json!({"kind": "creditBalance", "usedPercent": 17.0})));
        assert_eq!(other.auth, AgentAuthState::SignedIn);
        assert!(other.quotas.is_empty());
        assert!(other.detail.contains("cannot read it yet"));
        for silent in [Ok(json!({})), Err(RpcTransportError::ResponseDropped)] {
            assert_eq!(card(silent).auth, AgentAuthState::SignedOut);
        }
    }

    #[test]
    fn unknown_claude_labels_are_not_forwarded() {
        let parsed = parse_claude_auth(
            AgentKind::Claude,
            br#"{"loggedIn":true,"authMethod":"person@example.com","subscriptionType":"private-plan"}"#,
        );
        assert_eq!(parsed.auth, AgentAuthState::SignedIn);
        assert_eq!(parsed.auth_method, None);
        assert_eq!(parsed.subscription, None);
    }

    #[test]
    fn codex_parser_checks_signed_out_before_the_logged_in_substring() {
        let signed_out = parse_codex_auth(AgentKind::Codex, b"Not logged in");
        assert_eq!(signed_out.auth, AgentAuthState::SignedOut);
        let signed_in = parse_codex_auth(AgentKind::Codex, b"Logged in using ChatGPT");
        assert_eq!(signed_in.auth, AgentAuthState::SignedIn);
        assert_eq!(signed_in.auth_method.as_deref(), Some("ChatGPT"));
    }

    #[test]
    fn parses_bounded_normalized_quota_windows() {
        let codex = parse_codex_quotas(&json!({
            "rateLimits": {"primary": {"usedPercent": 57.2, "windowDurationMins": 10080, "resetsAt": 1788087735_u64}}
        }));
        assert_eq!(codex[0].remaining_percent, Some(43));
        assert_eq!(codex[0].resets_at.as_deref(), Some("Unix 1788087735"));
        // Named by length, in the words Claude Code's windows have.
        assert_eq!(window_label(300), "Five hour");
        assert_eq!(window_label(10_080), "Seven day");
        assert_eq!(window_label(2_880), "2 day");
        assert_eq!(window_label(180), "3 hour");
        assert_eq!(window_label(90), "90 minute");

        let claude = parse_claude_quotas(&json!({
            "rate_limits": {
                "five_hour": {"utilization": 5, "resets_at": 1788087000_u64},
                "seven_day": {"utilization": 97}
            }
        }));
        assert_eq!(claude[0].remaining_percent, Some(95));
        assert_eq!(claude[1].remaining_percent, Some(3));

        // `account/rateLimits/read` on 2026-10-10 (Codex 0.160.0, a Plus
        // account): the five hours spent, the week at 28%, each with its reset.
        let both = parse_codex_quotas(&json!({"rateLimits": {
            "primary": {"usedPercent": 100, "windowDurationMins": 300, "resetsAt": 1791633426_u64},
            "secondary": {"usedPercent": 28, "windowDurationMins": 10080, "resetsAt": 1792164457_u64},
            "credits": {"hasCredits": false, "unlimited": false, "balance": "0"}, "planType": "plus"
        }}));
        let read = |window: &AgentQuotaWindow| {
            (
                window.label.clone(),
                window.remaining_percent,
                window.resets_at.clone(),
            )
        };
        assert_eq!(
            both.iter().map(read).collect::<Vec<_>>(),
            [
                (
                    "Five hour".to_owned(),
                    Some(0),
                    Some("Unix 1791633426".to_owned())
                ),
                (
                    "Seven day".to_owned(),
                    Some(72),
                    Some("Unix 1792164457".to_owned())
                ),
            ]
        );
        assert_eq!(
            parse_codex_quotas(
                &json!({"rateLimits": {"primary": {"usedPercent": 1}, "secondary": null}})
            )
            .len(),
            1,
            "a window Codex leaves null is not a row"
        );
        assert_eq!(
            codex_plan(&json!({"rateLimits": {"planType": "plus"}})).as_deref(),
            Some("ChatGPT Plus")
        );
        assert_eq!(
            codex_plan(&json!({"rateLimits": {"planType": "x_internal"}})),
            None
        );

        // `get_usage` as 2.1.296's types give it: a model's own week where
        // the plan has one, the server's named buckets, and extra usage when
        // it is on. A null window is not this account's.
        let scoped = parse_claude_quotas(&json!({"rate_limits": {
            "five_hour": {"utilization": 12, "resets_at": "2026-10-10T14:00:00Z"},
            "seven_day": {"utilization": 40, "resets_at": "2026-10-14T03:00:00Z"},
            "seven_day_opus": {"utilization": 65, "resets_at": "2026-10-14T03:00:00Z"},
            "seven_day_sonnet": null,
            "seven_day_oauth_apps": {"utilization": null, "resets_at": null},
            "model_scoped": [
                {"display_name": "Fable", "utilization": 9, "resets_at": "2026-10-14T03:00:00Z"},
                {"display_name": "Opus", "utilization": 65, "resets_at": null},
                {"display_name": "<script>", "utilization": 1, "resets_at": null},
                {"display_name": "Unmeasured", "utilization": null, "resets_at": null}
            ],
            "extra_usage": {"is_enabled": true, "monthly_limit": 5000, "used_credits": 1250, "utilization": 25, "currency": "USD"}
        }}));
        assert_eq!(
            scoped
                .iter()
                .map(|window| (window.label.as_str(), window.remaining_percent))
                .collect::<Vec<_>>(),
            [
                ("Five hour", Some(88)),
                ("Seven day", Some(60)),
                ("Seven day · Opus", Some(35)),
                ("Seven day · Fable", Some(91)),
                ("Extra usage", Some(75)),
            ]
        );
        let off = parse_claude_quotas(&json!({"rate_limits": {
            "five_hour": {"utilization": 1}, "extra_usage": {"is_enabled": false, "utilization": 0}
        }}));
        assert_eq!(off.len(), 1, "extra usage that is off is not a window");

        let grok_value = json!({"config": {
            "creditUsagePercent": 25.0,
            "currentPeriod": {"type": "USAGE_PERIOD_TYPE_WEEKLY", "end": "2026-08-25T18:52:32Z"},
            "subscription_tier": "X Premium+"
        }});
        let grok = parse_grok_quotas(&grok_value);
        assert_eq!(grok[0].remaining_percent, Some(75));
        assert_eq!(
            parse_grok_subscription(&grok_value).as_deref(),
            Some("X Premium+")
        );
    }

    /// `_x.ai/auth/info` on 1.0.50: a signed-in account reports its
    /// email; an API key reports `email: null` beside names and ids
    /// that are never a public account.
    #[test]
    fn grok_account_is_only_a_reported_email() {
        let signed_in = json!({"email": " person@example.invalid ", "methodId": "cached_token",
            "firstName": "Person", "teamId": "team-1", "principalId": "user-1"});
        assert_eq!(
            grok_account_identity(&signed_in).and_then(|who| who.email),
            Some("person@example.invalid".to_owned())
        );
        // The ACP envelope shape answers the same.
        assert!(grok_account_identity(&json!({"result": signed_in})).is_some());
        let api_key = json!({"email": null, "methodId": "xai.api_key",
            "firstName": null, "teamId": null});
        assert_eq!(grok_account_identity(&api_key), None);
        assert_eq!(
            grok_account_identity(&json!({"email": "not-an-email", "methodId": "cached_token"})),
            None
        );
        assert_eq!(
            grok_account_identity(&json!({"methodId": "cached_token"})),
            None
        );
    }

    /// The 2026-10-10 1.0.46 `_x.ai/billing` body: a numeric used share, a
    /// weekly period whose end is 32 characters, and money fields that are
    /// not that share. Omitting the percent must not become 0%.
    #[test]
    fn grok_credit_usage_percent_fills_the_weekly_window() {
        let measured = json!({
            "config": {
                "creditUsagePercent": 2.0,
                "currentPeriod": {
                    "type": "USAGE_PERIOD_TYPE_WEEKLY",
                    "start": "2026-10-06T18:52:32.792759+00:00",
                    "end": "2026-10-13T18:52:32.792759+00:00"
                },
                "onDemandCap": {"val": 0},
                "onDemandUsed": {"val": 0},
                "prepaidBalance": {"val": 0}
            },
            "subscription_tier": "SuperGrok"
        });
        let grok = parse_grok_quotas(&measured);
        assert_eq!(grok.len(), 1);
        assert_eq!(grok[0].label, "Weekly limit");
        assert_eq!(grok[0].used_percent, Some(2));
        assert_eq!(grok[0].remaining_percent, Some(98));
        assert_eq!(
            grok[0].resets_at.as_deref(),
            Some("2026-10-13T18:52:32.792759+00:00")
        );
        assert_eq!(
            parse_grok_subscription(&measured).as_deref(),
            Some("SuperGrok")
        );

        let mut omitted = measured.clone();
        omitted["config"]
            .as_object_mut()
            .expect("config")
            .remove("creditUsagePercent");
        // Left out at zero, with the period named: nothing used yet.
        let unused = parse_grok_quotas(&omitted);
        assert_eq!(unused[0].label, "Weekly limit");
        assert_eq!(unused[0].used_percent, Some(0));
        assert_eq!(unused[0].remaining_percent, Some(100));
        assert!(unused[0].resets_at.is_some());
        // No period either: nothing is known, and nothing is claimed.
        let unknown = parse_grok_quotas(&json!({"config": {"onDemandCap": {"val": 0}}}));
        assert_eq!(unknown[0].used_percent, None);
        assert_eq!(unknown[0].remaining_percent, None);

        let wrapped = json!({"config": {
            "creditUsagePercent": {"val": 25},
            "currentPeriod": {"type": "USAGE_PERIOD_TYPE_WEEKLY", "end": "2026-08-25T18:52:32Z"}
        }});
        let wrapped_window = parse_grok_quotas(&wrapped);
        assert_eq!(wrapped_window[0].used_percent, Some(25));
        assert_eq!(wrapped_window[0].remaining_percent, Some(75));

        let nonsense = json!({"config": {"creditUsagePercent": 101.0}});
        assert_eq!(parse_grok_quotas(&nonsense)[0].used_percent, None);
    }

    #[test]
    fn claude_quota_keeps_unknown_percentages_and_omits_missing_windows() {
        for value in [
            json!({}),
            json!({"rate_limits":null}),
            json!({"rate_limits":{"five_hour":null,"seven_day":null}}),
            json!({"rate_limits_available":false,"rate_limits":{"five_hour":{"utilization":0}}}),
        ] {
            assert!(parse_claude_quotas(&value).is_empty());
        }
        for invalid in [json!(null), json!("0"), json!(-1), json!(101)] {
            let parsed = parse_claude_quotas(
                &json!({"rate_limits":{"five_hour":{"utilization":invalid,"resets_at":"private@example.com"}}}),
            );
            assert_eq!(parsed.len(), 1);
            assert_eq!(parsed[0].remaining_percent, None);
            assert_eq!(parsed[0].resets_at, None);
        }
        let fractional =
            parse_claude_quotas(&json!({"rate_limits":{"five_hour":{"utilization":0.4}}}));
        assert_eq!(
            fractional[0].used_percent,
            Some(0),
            "utilization is already a percentage, not a fraction"
        );
    }

    #[test]
    fn rejects_identity_shaped_quota_labels() {
        assert_eq!(safe_reset_label("tomorrow for person@example.com"), None);
    }
}
