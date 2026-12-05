use serde_json::Value;
use synchord_protocol::{AgentAuthState, AgentHealth, AgentKind, AgentModel, AgentQuotaWindow};

use super::shared;

pub(crate) const NOT_SIGNED_IN: &str =
    "Antigravity is not signed in. Sign in to Antigravity, then try again";

pub(crate) async fn health() -> AgentHealth {
    let mut result = AgentHealth {
        account: None,
        id: AgentKind::Antigravity,
        available: false,
        auth: AgentAuthState::Unknown,
        auth_method: None,
        subscription: None,
        quotas: Vec::new(),
        quotas_unavailable_reason: None,
        quotas_observed_at_ms: None,
        detail: "Antigravity language server has not answered".into(),
        actions: Vec::new(),
        allowance_resets: None,
    };
    let client = match shared().client().await {
        Ok(client) => client,
        Err(error) => {
            result.detail = error;
            return result;
        }
    };
    result.available = true;
    match client.call("GetAuthStatus", &serde_json::json!({})).await {
        Ok(auth)
            if auth
                .pointer("/authResult/hasValidAuth")
                .and_then(Value::as_bool)
                == Some(true) =>
        {
            result.auth = AgentAuthState::SignedIn;
            // The server signs in with Google and nothing else.
            result.auth_method = Some("Google account".into());
        }
        Ok(auth) if auth.get("authResult").is_some() => {
            result.auth = AgentAuthState::SignedOut;
            result.detail = "Antigravity language server requires its own sign-in".into();
            return result;
        }
        _ => {
            result.detail =
                "Antigravity language server did not report its authentication state".into();
            return result;
        }
    }
    let params = serde_json::json!({});
    let (status, summary) = tokio::join!(
        client.call("GetUserStatus", &params),
        client.call("RetrieveUserQuotaSummary", &params),
    );
    match &status {
        Ok(status) => {
            result.account = account_identity(status);
            apply_status(&mut result, status);
        }
        Err(error) => result.detail = error.clone(),
    }
    // A served summary is authoritative, even when it has no readings. Only
    // an unavailable method keeps the older inferred per-model pools. A model
    // none of its groups names keeps its own reading beside them.
    if let Ok(summary) = summary {
        result.quotas = super::quota_summary::windows(&summary, status.as_ref().ok());
        if let Ok(status) = &status
            && super::quota_summary::has_groups(&summary)
        {
            result.quotas.extend(unlisted_quotas(status, &summary));
        }
        result.quotas_observed_at_ms = Some(crate::muse_allowance::now_ms());
    }
    result
}

/// The models no group of the summary names, each with its own reading, once
/// whatever its effort: Gemini 4 Argon's allowance is a week of its own, while the summary's groups list Gemini Flash and Pro,
/// and Claude and GPT, alone. One the server reads nothing for stays, said
/// as not reported.
fn unlisted_quotas(status: &Value, summary: &Value) -> Vec<AgentQuotaWindow> {
    let mut seen: Vec<&str> = Vec::new();
    let mut rows = Vec::new();
    for (label, remaining_percent, resets_at) in readings(status) {
        let name = super::model_menu::variant(label).map_or(label, |(base, _)| base);
        if seen.contains(&name) {
            continue;
        }
        seen.push(name);
        if super::quota_summary::names_model(summary, label) {
            continue;
        }
        rows.push(AgentQuotaWindow {
            label: name.to_owned(),
            models: Some(own_models(status, name)),
            remaining_percent,
            used_percent: remaining_percent.map(|p| 100 - p),
            resets_at,
        });
    }
    rows
}

fn account_identity(status: &Value) -> Option<synchord_protocol::AgentAccountIdentity> {
    crate::agent_health::account_email(&status["userStatus"]["email"])
}

fn own_models(status: &Value, name: &str) -> Vec<String> {
    model_variants(status)
        .into_iter()
        .filter(|model| {
            super::model_menu::variant(&model.id).map_or(model.id.as_str(), |(base, _)| base)
                == name
        })
        .map(|model| model.id)
        .collect()
}

#[cfg(test)]
pub(crate) fn models(status: &Value) -> Vec<AgentModel> {
    super::model_menu::models(status, None)
}

pub(super) fn model_variants(status: &Value) -> Vec<AgentModel> {
    ordered_configs(status)
        .into_iter()
        .filter_map(|config| {
            if config["disabled"].as_bool() == Some(true) {
                return None;
            }
            let label = config["label"].as_str()?.trim();
            let native = config
                .pointer("/modelOrAlias/model")
                .and_then(Value::as_str)
                .or_else(|| config["modelId"].as_str())?;
            if label.is_empty() || native.is_empty() {
                return None;
            }
            // Stable labels are the public selection identity. Placeholder enum
            // values are resolved from each server reading and never persisted.
            Some(AgentModel {
                id: label.to_owned(),
                aliases: None,
                name: Some(label.to_owned()),
                description: model_description(config),
            })
        })
        .collect()
}

fn model_description(config: &Value) -> Option<String> {
    let words = ["tagTitle", "tagDescription", "description"]
        .into_iter()
        .filter_map(|field| config[field].as_str().map(str::trim))
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>();
    (!words.is_empty()).then(|| words.join(" · "))
}

/// The desktop's first named sort is its recommended menu. Unknown models
/// follow it deterministically; a shuffled configuration response is not an
/// ordering signal. Quota rows use this same order, including unknown readings.
fn ordered_configs(status: &Value) -> Vec<&Value> {
    let labels = status
        .pointer("/userStatus/cascadeModelConfigData/clientModelSorts")
        .and_then(Value::as_array)
        .and_then(|sorts| sorts.first())
        .and_then(|sort| sort["groups"].as_array())
        .into_iter()
        .flatten()
        .flat_map(|group| group["modelLabels"].as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .collect::<Vec<_>>();
    let mut rows = configs(status).collect::<Vec<_>>();
    rows.sort_by(|left, right| {
        let label = |row: &Value| row["label"].as_str().unwrap_or("").to_owned();
        let left = label(left);
        let right = label(right);
        let rank = |label: &str| {
            labels
                .iter()
                .position(|known| *known == label)
                .unwrap_or(usize::MAX)
        };
        rank(&left)
            .cmp(&rank(&right))
            .then_with(|| crate::model_catalog::newest_first(&left, &right))
    });
    rows.dedup_by(|left, right| left["label"] == right["label"]);
    rows
}

pub(crate) fn default_model(status: &Value) -> Option<String> {
    let reported = status.pointer("/userStatus/cascadeModelConfigData/defaultOverrideModelConfig");
    configs(status)
        .filter(|row| row["disabled"].as_bool() != Some(true))
        .find(|row| {
            reported.is_some_and(|default| {
                default["label"]
                    .as_str()
                    .is_some_and(|label| row["label"].as_str() == Some(label))
                    || default
                        .pointer("/modelOrAlias/model")
                        .and_then(Value::as_str)
                        .filter(|model| !model.is_empty())
                        .is_some_and(|model| {
                            row.pointer("/modelOrAlias/model").and_then(Value::as_str)
                                == Some(model)
                        })
            })
        })
        .and_then(|row| row["label"].as_str())
        .filter(|label| {
            model_variants(status)
                .iter()
                .any(|model| model.id == *label)
        })
        .map(str::to_owned)
        .or_else(|| {
            model_variants(status)
                .into_iter()
                .next()
                .map(|model| model.id)
        })
}

pub(crate) fn configs(status: &Value) -> impl Iterator<Item = &Value> {
    status
        .pointer("/userStatus/cascadeModelConfigData/clientModelConfigs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

/// Each model variant's own reading, in the recommended order: its label,
/// the share left and the reset, either of which the server may leave out.
fn readings(status: &Value) -> impl Iterator<Item = (&str, Option<u8>, Option<String>)> {
    ordered_configs(status).into_iter().filter_map(|config| {
        if config["disabled"].as_bool() == Some(true) {
            return None;
        }
        let quota = config.get("quotaInfo")?;
        Some((
            config["label"].as_str()?,
            quota["remainingFraction"]
                .as_f64()
                .filter(|f| f.is_finite() && (0.0..=1.0).contains(f))
                .map(|f| (f * 100.0).round() as u8),
            quota["resetTime"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
        ))
    })
}

/// One model's own allowance, under its own label: what a conversation on
/// that model has left, whatever pool the usage page shows it in.
pub(crate) fn model_quota(status: &Value, label: &str) -> Option<AgentQuotaWindow> {
    readings(status).find(|(model, _, _)| *model == label).map(
        |(model, remaining_percent, resets_at)| AgentQuotaWindow {
            label: model.to_owned(),
            models: Some(vec![model.to_owned()]),
            remaining_percent,
            used_percent: remaining_percent.map(|p| 100 - p),
            resets_at,
        },
    )
}

/// One row for each allowance pool. The server gives every model variant a
/// reading and names no pool: the variants of one pool have the same share
/// left and the same reset (`QuotaInfo` is those two fields alone; 2.19.1 and
/// 2.22.0), and fourteen equal rows filled the usage
/// page. Equal readings are one row naming its
/// models, each once whatever its effort, in the server's order; a reading
/// that is everyone's is "All models". Unmeasured models are one row too.
pub(crate) fn quotas(status: &Value) -> Vec<AgentQuotaWindow> {
    struct Pool<'a> {
        names: Vec<&'a str>,
        models: Vec<String>,
        remaining: Option<u8>,
        resets: Option<String>,
    }
    let offered = model_variants(status);
    let mut pools: Vec<Pool<'_>> = Vec::new();
    let mut models = 0;
    for (label, remaining, resets) in readings(status) {
        models += 1;
        let name = super::model_menu::variant(label).map_or(label, |(base, _)| base);
        match pools
            .iter_mut()
            .find(|pool| pool.remaining == remaining && pool.resets == resets)
        {
            Some(pool) => {
                if !pool.names.contains(&name) {
                    pool.names.push(name);
                }
                if offered.iter().any(|model| model.id == label) {
                    pool.models.push(label.to_owned());
                }
            }
            None => pools.push(Pool {
                names: vec![name],
                models: offered
                    .iter()
                    .filter(|model| model.id == label)
                    .map(|model| model.id.clone())
                    .collect(),
                remaining,
                resets,
            }),
        }
    }
    let shared_by_all = pools.len() == 1 && models > 1;
    pools
        .into_iter()
        .map(|pool| AgentQuotaWindow {
            models: Some(pool.models),
            label: if shared_by_all {
                "All models".to_owned()
            } else {
                pool.names.join(", ")
            },
            remaining_percent: pool.remaining,
            used_percent: pool.remaining.map(|p| 100 - p),
            resets_at: pool.resets,
        })
        .collect()
}

/// The plan by the name its vendor sells it under. The server says it twice:
/// `userTier.name` is the whole name ("Google AI Pro") and
/// `planInfo.planName` the short one ("Pro"); measured on 2.19.1 with a
/// signed-in account, 2026-10-14. The whole name where there is one.
fn plan_name(status: &Value) -> Option<String> {
    [
        "/userStatus/userTier/name",
        "/userStatus/planStatus/planInfo/planName",
        "/userStatus/planInfo/planName",
    ]
    .into_iter()
    .filter_map(|path| status.pointer(path).and_then(Value::as_str))
    .map(str::trim)
    .find(|name| !name.is_empty())
    .map(str::to_owned)
}

/// The length of the account's allowance window in minutes, once a reading
/// has shown it; zero until then. See `measured_window`.
static WINDOW_MINUTES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn reset_ms(resets_at: &str) -> Option<u64> {
    chrono::DateTime::parse_from_rfc3339(resets_at)
        .ok()
        .and_then(|at| u64::try_from(at.timestamp_millis()).ok())
}

/// How long an allowance window is, read off a pool nobody has used yet. The
/// server gives a pool its share and its reset and never the window's length
/// (`QuotaInfo` is those two fields), but a pool at its whole share resets
/// one window from now: measured 2026-10-14 on a Google AI Pro account, an
/// unused pool read five hours ahead to the second while a used one read
/// five hours from its first use. A reading the server has kept for a few
/// minutes is short of the hour, never past it, so the distance is taken up
/// to the hour when it lacks a quarter of one or less. Pools that disagree
/// measure nothing.
fn measured_window(status: &Value, now_ms: u64) -> Option<u32> {
    const QUARTER: u64 = 15 * 60;
    let mut found = None;
    for config in status
        .pointer("/userStatus/cascadeModelConfigData/clientModelConfigs")?
        .as_array()?
    {
        let quota = &config["quotaInfo"];
        if quota["remainingFraction"].as_f64() != Some(1.0) {
            continue;
        }
        let Some(ahead) = quota["resetTime"]
            .as_str()
            .and_then(reset_ms)
            .and_then(|reset| reset.checked_sub(now_ms))
            .map(|ms| ms / 1000)
        else {
            continue;
        };
        let hours = (ahead + QUARTER) / 3600;
        let window = hours * 3600;
        if !(1..=24 * 7).contains(&hours) || ahead > window + 60 {
            return None;
        }
        let minutes = u32::try_from(hours * 60).ok()?;
        if found.is_some_and(|other| other != minutes) {
            return None;
        }
        found = Some(minutes);
    }
    found
}

/// The window's length before the name of each pool whose reset lies within
/// it: "Five hour · Gemini 3.8 Flash". A pool that reports no reset, or one
/// further off than a window (a longer limit this account met), keeps its
/// name alone, as every pool does while no window has been measured.
fn name_windows(rows: &mut [AgentQuotaWindow], minutes: u32, now_ms: u64) {
    let window_ms = u64::from(minutes) * 60_000;
    for row in rows {
        let within = row
            .resets_at
            .as_deref()
            .and_then(reset_ms)
            .and_then(|reset| reset.checked_sub(now_ms))
            .is_some_and(|ahead| ahead > 0 && ahead <= window_ms + 60_000);
        if within {
            row.label = format!(
                "{} · {}",
                crate::agent_health::window_label(u64::from(minutes)),
                row.label
            );
        }
    }
}

fn apply_status(result: &mut AgentHealth, status: &Value) {
    use std::sync::atomic::Ordering;
    let now_ms = crate::muse_allowance::now_ms();
    result.subscription = plan_name(status);
    result.quotas = quotas(status);
    if let Some(minutes) = measured_window(status, now_ms) {
        WINDOW_MINUTES.store(minutes, Ordering::Relaxed);
    }
    // A reading with every pool in use measures nothing; the last one that
    // did still says how long the window is.
    match WINDOW_MINUTES.load(Ordering::Relaxed) {
        0 => {}
        minutes => name_windows(&mut result.quotas, minutes, now_ms),
    }
    result.quotas_observed_at_ms = Some(now_ms);
    result.detail =
        "Account, plan and model allowances reported by Antigravity's local desktop server".into();
}

fn available_reasoning_efforts(
    model_efforts: &[synchord_protocol::ModelReasoningEfforts],
) -> Vec<String> {
    super::model_menu::tier_values()
        .filter(|effort| {
            model_efforts
                .iter()
                .any(|row| row.efforts.iter().any(|value| value == effort))
        })
        .map(str::to_owned)
        .collect()
}

/// Discovery never downloads a runtime or exposes vendor configuration rows.
pub(crate) async fn descriptor() -> synchord_protocol::AgentTransportDescriptor {
    use synchord_protocol::{AgentCapability as C, AgentPath, SessionTransport};
    let mut path = super::install::selected().ok().filter(|p| p.is_file());
    let status = if path.is_some() {
        match shared().client().await {
            Ok(client) => client
                .call("GetUserStatus", &serde_json::json!({}))
                .await
                .ok(),
            Err(_) => None,
        }
    } else {
        None
    };
    let custom_orchestrator =
        super::orchestrator::supports_custom(shared().effective_version().await.as_deref());
    let (models, model_efforts) = status
        .as_ref()
        .map(|v| {
            (
                super::model_menu::models_for_version(v, None, custom_orchestrator),
                super::model_menu::launch_efforts_for_version(v, custom_orchestrator),
            )
        })
        .unwrap_or_default();
    let version = match shared().running_info().await {
        Some((running, version)) => {
            path = Some(running);
            version
        }
        None => None,
    };
    let reasoning_efforts = available_reasoning_efforts(&model_efforts);
    synchord_protocol::AgentTransportDescriptor {
        id: SessionTransport::AntigravityServer, name: "Antigravity language server".into(),
        available: path.is_some(), preferred: true, version,
        path: path.and_then(|p| AgentPath::new(p.to_string_lossy().into_owned()).ok()),
        capabilities: vec![C::StreamingMessages, C::ToolCalls, C::Cancellation, C::ModelSelection, C::ReasoningEffort, C::Approvals, C::UserQuestions, C::LaunchPermissionMode],
        models: models.iter().map(|m| m.id.clone()).collect(), model_details: models,
        reasoning_efforts, model_reasoning_efforts: model_efforts,
        description: "Antigravity's own desktop server, run by Synchord for its conversations: approvals inside the turn, steering, native commands and skills, fork and conversation rewind. Each conversation keeps its own permission mode. It needs its component installed and its own sign-in; reasoning is chosen with the model variant. Conversations from the retired CLI route stay readable.".into(),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn account_identity_uses_only_the_public_user_status_email() {
        let status = serde_json::json!({"userStatus":{"email":"person@example.invalid","accessToken":"private","userId":"unverified"}});
        let identity = super::account_identity(&status).unwrap();
        assert_eq!(identity.email.as_deref(), Some("person@example.invalid"));
        assert_eq!(identity.id, None);
        assert!(
            !serde_json::to_string(&identity)
                .unwrap()
                .contains("private")
        );
        assert_eq!(
            super::account_identity(&serde_json::json!({"userStatus":{"accessToken":"private"}})),
            None
        );
    }

    use super::*;

    #[test]
    fn the_plan_is_named_whole_where_the_server_says_so() {
        // Both names, as a signed-in 2.19.1 answered on 2026-10-14.
        let both = serde_json::json!({"userStatus": {
            "planStatus": {"planInfo": {"planName": "Pro", "teamsTier": "TEAMS_TIER_PRO"}},
            "userTier": {"id": "g1-pro-tier", "name": "Google AI Pro"}}});
        assert_eq!(plan_name(&both).as_deref(), Some("Google AI Pro"));
        let short = serde_json::json!({"userStatus": {"planStatus": {"planInfo": {"planName": "Pro"}}, "userTier": {"name": " "}}});
        assert_eq!(plan_name(&short).as_deref(), Some("Pro"));
        assert_eq!(plan_name(&serde_json::json!({"userStatus": {}})), None);
    }

    /// A status of pools: each a label, a share left and seconds to its reset.
    fn pools(now_ms: u64, rows: &[(&str, f64, i64)]) -> Value {
        let at = |seconds: i64| {
            chrono::DateTime::from_timestamp_millis(now_ms as i64 + seconds * 1000)
                .unwrap()
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
        };
        let configs: Vec<Value> = rows
            .iter()
            .map(|(label, share, seconds)| {
                serde_json::json!({"label": label,
                "quotaInfo": {"remainingFraction": share, "resetTime": at(*seconds)}})
            })
            .collect();
        serde_json::json!({"userStatus": {"cascadeModelConfigData": {"clientModelConfigs": configs}}})
    }

    #[test]
    fn an_untouched_pool_measures_the_window_and_nothing_else_does() {
        let now = 1_791_940_000_000_u64;
        const H: i64 = 3600;
        // Five hours to the second, and with it a pool in use.
        let fresh = pools(now, &[("Used", 0.94, 5 * H - 900), ("Unused", 1.0, 5 * H)]);
        assert_eq!(measured_window(&fresh, now), Some(300));
        // A reading the server kept for some minutes is short of the hour.
        assert_eq!(
            measured_window(&pools(now, &[("Unused", 1.0, 5 * H - 120)]), now),
            Some(300)
        );
        assert_eq!(
            measured_window(&pools(now, &[("Unused", 1.0, 5 * H - 14 * 60)]), now),
            Some(300)
        );
        // Half an hour short is not a window anyone can name, nor is a minute past one.
        assert_eq!(
            measured_window(&pools(now, &[("Unused", 1.0, 5 * H - 30 * 60)]), now),
            None
        );
        assert_eq!(
            measured_window(&pools(now, &[("Unused", 1.0, 5 * H + 5 * 60)]), now),
            None
        );
        // Nothing untouched, nothing measured; a share that only rounds to the whole is in use.
        assert_eq!(
            measured_window(&pools(now, &[("Used", 0.5, 2 * H)]), now),
            None
        );
        assert_eq!(
            measured_window(&pools(now, &[("Nearly", 0.999, 5 * H)]), now),
            None
        );
        // Two untouched pools that disagree measure nothing; a week is a window too.
        assert_eq!(
            measured_window(&pools(now, &[("A", 1.0, 5 * H), ("B", 1.0, 24 * H)]), now),
            None
        );
        assert_eq!(
            measured_window(&pools(now, &[("A", 1.0, 7 * 24 * H)]), now),
            Some(10_080)
        );
        assert_eq!(
            measured_window(&pools(now, &[("A", 1.0, 8 * 24 * H)]), now),
            None
        );
        assert_eq!(measured_window(&serde_json::json!({}), now), None);
    }

    #[test]
    fn pools_within_the_window_carry_its_length_before_their_names() {
        let now = 1_791_940_000_000_u64;
        const H: i64 = 3600;
        let status = pools(
            now,
            &[
                ("Flash", 0.94, 5 * H - 900),
                ("Sonnet", 1.0, 5 * H),
                ("Locked", 0.0, 3 * 24 * H),
            ],
        );
        let mut rows = quotas(&status);
        rows.push(AgentQuotaWindow {
            label: "Unmeasured".into(),
            models: None,
            used_percent: None,
            remaining_percent: None,
            resets_at: None,
        });
        name_windows(&mut rows, 300, now);
        let mut labels: Vec<&str> = rows.iter().map(|row| row.label.as_str()).collect();
        labels.sort_unstable();
        // The pool locked for days is past a window: its name alone, as the unmeasured one's.
        assert_eq!(
            labels,
            [
                "Five hour · Flash",
                "Five hour · Sonnet",
                "Locked",
                "Unmeasured"
            ]
        );
        let flash = rows
            .iter()
            .find(|row| row.label.ends_with("Flash"))
            .unwrap();
        assert_eq!(flash.remaining_percent, Some(94));
    }

    #[test]
    fn vendor_menu_default_and_notices_survive_shuffled_readings() {
        let mut status: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/antigravity-server-model-menu-recorded.json"
        ))
        .unwrap();
        let before = model_variants(&status);
        assert_eq!(before[0].id, "Gemini 3.8 Flash (High)");
        assert_eq!(
            default_model(&status).as_deref(),
            Some("Gemini 3.8 Flash (High)")
        );
        assert!(
            before
                .iter()
                .find(|model| model.id == "Gemini 3.6 Flash (Low)")
                .unwrap()
                .description
                .as_deref()
                .unwrap()
                .contains("Leaving Soon")
        );
        let configs = status
            .pointer_mut("/userStatus/cascadeModelConfigData/clientModelConfigs")
            .unwrap()
            .as_array_mut()
            .unwrap();
        for row in configs.iter_mut() {
            row["quotaInfo"] = serde_json::json!({});
        }
        configs.reverse();
        assert_eq!(model_variants(&status), before);
        // Unmeasured, they are one row; a second reading splits it, and each
        // row names its models once, in the same recommended order.
        let unmeasured = quotas(&status);
        assert_eq!(unmeasured.len(), 1);
        assert_eq!(unmeasured[0].label, "All models");
        assert_eq!(unmeasured[0].remaining_percent, None);
        let configs = status
            .pointer_mut("/userStatus/cascadeModelConfigData/clientModelConfigs")
            .unwrap()
            .as_array_mut()
            .unwrap();
        let measured = configs
            .iter()
            .position(|row| row["label"] == before[0].id.as_str())
            .unwrap();
        configs[measured]["quotaInfo"] = serde_json::json!({"remainingFraction": 0.25});
        let split = quotas(&status);
        assert_eq!(split.len(), 2);
        let names = |label: &str| label.split(", ").map(str::to_owned).collect::<Vec<_>>();
        let mut expected: Vec<String> = Vec::new();
        for row in &before {
            let name = super::super::model_menu::variant(&row.id)
                .map_or(row.id.as_str(), |(base, _)| base)
                .to_owned();
            if !expected.contains(&name) {
                expected.push(name);
            }
        }
        assert_eq!(
            split[0].label, expected[0],
            "the measured one, first in order"
        );
        assert_eq!(split[0].remaining_percent, Some(25));
        assert_eq!(
            names(&split[1].label),
            expected,
            "each model once, in order"
        );
    }

    #[test]
    fn model_allowances_preserve_missing_measurements_and_stable_labels() {
        let recorded: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/antigravity-server-user-status-recorded.json"
        ))
        .unwrap();
        assert_eq!(models(&recorded).len(), 7);
        assert!(
            model_variants(&recorded)
                .iter()
                .any(|m| m.id == "Gemini 3.6 Flash (Low)")
        );
        // Fourteen variants, one reading: the pool is shown once.
        let pooled = quotas(&recorded);
        assert_eq!(pooled.len(), 1);
        assert_eq!(pooled[0].label, "All models");
        assert_eq!(pooled[0].remaining_percent, Some(50));
        assert_eq!(
            pooled[0].models.as_ref().unwrap().len(),
            model_variants(&recorded).len()
        );
        let status: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/antigravity-server-user-status.json"
        ))
        .unwrap();
        // Low and High of one model share a reading; the unmeasured one is
        // a row of its own.
        let windows = quotas(&status);
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].label, "Gemini 3.6 Flash");
        assert_eq!(windows[0].remaining_percent, Some(80));
        assert_eq!(windows[0].used_percent, Some(20));
        assert_eq!(
            windows[0].resets_at.as_deref(),
            Some("2026-10-07T12:00:00Z")
        );
        assert_eq!(windows[1].remaining_percent, None);
        assert_eq!(windows[1].used_percent, None);
        assert_eq!(models(&status)[0].id, "Gemini 3.6 Flash (Low)");
        let invalid = serde_json::json!({"userStatus":{"cascadeModelConfigData":{"clientModelConfigs":[
            {"label":"invalid","quotaInfo":{"remainingFraction":1.2}},
            {"label":"exhausted","quotaInfo":{"remainingFraction":0.0}}
        ]}}});
        assert_eq!(
            quotas(&invalid)
                .iter()
                .find(|row| row.label == "invalid")
                .unwrap()
                .remaining_percent,
            None
        );
        assert_eq!(
            quotas(&invalid)
                .iter()
                .find(|row| row.label == "exhausted")
                .unwrap()
                .remaining_percent,
            Some(0)
        );
    }

    #[test]
    fn own_readings_name_their_ids_and_legacy_pools_keep_variants_with_their_reading() {
        let status = serde_json::json!({"userStatus":{"cascadeModelConfigData":{"clientModelConfigs":[
            {"label":"Gemini 4 Argon (Low)","modelId":"argon-low","quotaInfo":{"remainingFraction":0.5}},
            {"label":"Gemini 4 Argon (High)","modelId":"argon-high","quotaInfo":{"remainingFraction":0.25}}
        ]}}});
        let rows = quotas(&status);
        assert_eq!(rows.len(), 2);
        for row in rows {
            let id = if row.remaining_percent == Some(50) {
                "Gemini 4 Argon (Low)"
            } else {
                "Gemini 4 Argon (High)"
            };
            assert_eq!(row.models, Some(vec![id.to_owned()]));
        }
        let own = model_quota(&status, "Gemini 4 Argon (High)").unwrap();
        assert_eq!(own.models, Some(vec!["Gemini 4 Argon (High)".into()]));
        let summary = serde_json::json!({"response":{"groups":[{"displayName":"Gemini Models",
            "description":"Models within this group: Gemini Flash, Gemini Pro","buckets":[]}]}});
        let rows = unlisted_quotas(&status, &summary);
        assert_eq!(rows.len(), 1);
        let ids = rows[0].models.as_ref().unwrap();
        assert_eq!(ids.len(), 2);
        assert!(ids.contains(&"Gemini 4 Argon (Low)".into()));
        assert!(ids.contains(&"Gemini 4 Argon (High)".into()));
    }

    #[test]
    fn disabled_models_do_not_emit_empty_quota_rows_and_xhigh_appears_in_descriptor_efforts() {
        let status = serde_json::json!({"userStatus":{"cascadeModelConfigData":{"clientModelConfigs":[
            {"label":"Gemini 4 Neon (High)","modelId":"gemini-4-neon-high","quotaInfo":{"remainingFraction":0.91}},
            {"label":"Gemini 4 Neon (XHigh)","modelId":"gemini-4-neon-xhigh","quotaInfo":{"remainingFraction":0.91}},
            {"label":"Gemini 4 Neon (Medium)","modelId":"gemini-4-neon-medium","quotaInfo":{"remainingFraction":0.91}},
            {"label":"Gemini 4 Neon (Low)","modelId":"gemini-4-neon-low","quotaInfo":{"remainingFraction":0.91}},
            {"label":"Gemini 4 Carbon","modelId":"gemini-4-carbon-disabled","disabled":true,"quotaInfo":{}},
            {"label":"Gemini 3.8 Flash (Low)","modelId":"gemini-3.8-flash-low","quotaInfo":{}}
        ]}}});
        let summary = serde_json::json!({"response":{"groups":[
            {"displayName":"Gemini Models","description":"Models within this group: Gemini 4 Neon","buckets":[]}
        ]}});
        // Disabled models are excluded even when they carry an empty quotaInfo,
        // while enabled unmeasured models remain visible.
        let unlisted = unlisted_quotas(&status, &summary);
        assert_eq!(unlisted.len(), 1);
        assert_eq!(unlisted[0].label, "Gemini 3.8 Flash");
        assert_eq!(
            unlisted[0].models,
            Some(vec!["Gemini 3.8 Flash (Low)".into()])
        );
        assert!(!quotas(&status).iter().any(|w| w.label.contains("Carbon")));

        let model_efforts = super::super::model_menu::launch_efforts_for_version(&status, false);
        assert_eq!(
            available_reasoning_efforts(&model_efforts),
            ["low", "medium", "high", "xhigh"]
        );
    }
}
