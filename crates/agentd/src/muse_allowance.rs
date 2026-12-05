//! The newest plan allowance a Muse Code host reported, kept beside the
//! durable state.
//!
//! Muse reports its plan windows with a model call (`usage/changed`); a
//! host that has made none answers `usage/read` with `{}`. Since then a host with a Meta-account
//! sign-in can also mint a fresh reading without a model call
//! (`usage/refresh`, measured on 1.4.24), and a minted reading is
//! kept here the same way. The reading lived in the conversation
//! that received it, so Muse's card on the Usage page stayed empty unless a
//! Muse conversation was open, and emptied again when it closed or was
//! released (reported 2026-09-25). Helicon keeps the newest reading any host
//! reported and shows its age; this keeps it across restarts too, and it is
//! only ever shown with the time Muse reported it.
//!
//! A reading belongs to the credential Muse used then. The account check
//! notes which credential is in effect (`account/read`), and a reading kept
//! under another is dropped rather than shown as this one's.

use std::path::Path;
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use synchord_protocol::AgentQuotaWindow;

const ALLOWANCE_FILE: &str = "muse-allowance.json";
/// A saved reading is a few hundred bytes; a file far past that is not one.
const MAX_ALLOWANCE_BYTES: u64 = 64 * 1024;

/// Conversations and the account check write the same file.
static WRITING: Mutex<()> = Mutex::new(());

#[derive(Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    /// The credential the last account check found in effect: its kind and a
    /// hash of Muse's label for it, never the label, which for an account
    /// sign-in is the account's identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    credential: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reading: Option<Reading>,
}

/// One `SubscriptionUsage` as Muse sent it. Its `tier` is the provider's id
/// for the plan, opaque and never shown; it is kept so that the plan can be
/// named where the id has been measured against a name (`plan_name`).
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Reading {
    /// When the host received it.
    pub(crate) observed_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    window: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    weekly: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tier: Option<String>,
}

/// The plan a tier id is, where the two have been seen together. MSP names a
/// plan by the provider's id alone (`SubscriptionUsage.tier`, "verbatim");
/// the name a person knows reaches only Muse's own terminal interface, which
/// gets it from Meta at sign-in (`subs_tier_name`) and shows it under
/// `/status` as "Subscription · <name>". Neither `account/read` nor
/// `usage/read` carries it (1.4.7's exported schema). So a pair
/// is written here when it is measured: the id from `usage/changed` and the
/// name from `/status`, the same account on the same day. An id not listed
/// has no name here, and the card says only how the account is signed in.
/// The published plans are Everyday, High, Power and Maximum Usage
/// (dev.meta.ai/docs/muse-code/subscriptions).
pub(crate) fn plan_name(tier: &str) -> Option<&'static str> {
    match tier {
        MEASURED_HIGH_USAGE => Some("Muse Code High Usage"),
        MEASURED_POWER_USAGE => Some("Muse Code Power Usage"),
        _ => None,
    }
}
/// Measured 2026-10-14 on the user's account: `usage/changed` named this
/// tier, and `/status` in Muse's own interface read "Subscription · Muse
/// Code High Usage" the same day. The id is not the plan's alone: the same
/// account's frame of 2026-09-19 named another (`27681393394859588`), so a
/// change of plan, or of subscription, leaves the card without a name until
/// the new id is measured -- never with the old name.
const MEASURED_HIGH_USAGE: &str = "27681527378179523";
/// The same account after the person moved it to Power Usage: `usage/changed` named this tier that afternoon, and the card
/// had no name for it.
const MEASURED_POWER_USAGE: &str = "27681631238169137";

impl Reading {
    /// The plan this reading was made under, where its tier has a name.
    pub(crate) fn plan(&self) -> Option<&'static str> {
        self.tier.as_deref().and_then(plan_name)
    }

    /// The provider's id for that plan, opaque: compared, never shown.
    pub(crate) fn tier(&self) -> Option<&str> {
        self.tier.as_deref()
    }

    /// The windows as of `now_ms`: one that has reset since the reading has
    /// no share left to report until Muse reports again.
    pub(crate) fn windows(&self, now_ms: u64) -> Vec<AgentQuotaWindow> {
        allowance(
            &json!({"window": self.window, "weekly": self.weekly}),
            now_ms,
        )
    }
}

/// Keep `observed`, a `SubscriptionUsage`, unless the kept reading is as new
/// or newer; whether it was kept.
pub(crate) fn record(root: &Path, observed: &Value) -> bool {
    let Some(observed_at_ms) = observed.get("observedAtMs").and_then(Value::as_u64) else {
        return false;
    };
    if allowance(observed, 0).is_empty() {
        return false;
    }
    let reading = Reading {
        observed_at_ms,
        window: observed.get("window").cloned(),
        weekly: observed.get("weekly").cloned(),
        // An id is a short run of letters and digits; anything else is not kept.
        tier: observed
            .get("tier")
            .and_then(Value::as_str)
            .filter(|tier| {
                (1..=64).contains(&tier.len())
                    && tier
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
            })
            .map(str::to_owned),
    };
    let _writing = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
    let mut saved = load(root).unwrap_or_default();
    if saved
        .reading
        .as_ref()
        .is_some_and(|kept| kept.observed_at_ms >= observed_at_ms)
    {
        return false;
    }
    saved.reading = Some(reading);
    store(root, &saved);
    true
}

/// The kept reading, if any.
pub(crate) fn last(root: &Path) -> Option<Reading> {
    load(root)?.reading
}

/// The account check found `credential` in effect (see `credential`). A
/// reading kept under another credential is another account's, or another
/// key's, and goes. A reading kept before any check stays: nothing says whose
/// it is not.
pub(crate) fn note_credential(root: &Path, credential: &str) {
    let _writing = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
    let mut saved = load(root).unwrap_or_default();
    if saved.credential.as_deref() == Some(credential) {
        return;
    }
    if saved.credential.is_some() {
        saved.reading = None;
    }
    saved.credential = Some(credential.to_owned());
    store(root, &saved);
}

/// A credential as `account/read` describes it, without its label: the
/// label's FNV-1a hash stands for it. `META_API_KEY` is labelled by the
/// variable's name, so two keys set there are one credential here.
pub(crate) fn credential(state: &str, label: Option<&str>) -> String {
    let hash = label
        .unwrap_or_default()
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
        });
    format!("{state}:{hash:016x}")
}

/// MSP's subscription usage as allowance windows. The rolling window is named
/// by its reported length and the weekly block as weekly; the tier is not
/// shown. `usedPercent` may exceed 100 when over quota, which leaves nothing
/// remaining rather than an invalid reading. A window whose reset time is at
/// or before `now_ms` has reset since, and its share is left unknown.
pub(crate) fn allowance(observed: &Value, now_ms: u64) -> Vec<AgentQuotaWindow> {
    let block = |label: String, block: &Value| {
        let used = block.get("usedPercent").and_then(Value::as_u64)?.min(100) as u8;
        let resets_at_ms = block.get("resetsAtMs").and_then(Value::as_u64);
        let reset_since = resets_at_ms.is_some_and(|at| at <= now_ms);
        Some(AgentQuotaWindow {
            models: None,
            label,
            used_percent: (!reset_since).then_some(used),
            remaining_percent: (!reset_since).then_some(100 - used),
            resets_at: resets_at_ms.map(|ms| format!("Unix {}", ms / 1000)),
        })
    };
    let mut windows = Vec::new();
    if let Some(window) = observed.get("window") {
        let label = match window.get("windowDurationMins").and_then(Value::as_u64) {
            Some(300) => "Five hour".to_owned(),
            Some(minutes) if minutes > 0 && minutes % 60 == 0 => format!("{} hour", minutes / 60),
            Some(minutes) if minutes > 0 => format!("{minutes} minute"),
            _ => "Rolling window".to_owned(),
        };
        windows.extend(block(label, window));
    }
    if let Some(weekly) = observed.get("weekly") {
        windows.extend(block("Weekly".to_owned(), weekly));
    }
    windows
}

pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

fn load(root: &Path) -> Option<Saved> {
    let path = root.join(ALLOWANCE_FILE);
    if std::fs::metadata(&path).ok()?.len() > MAX_ALLOWANCE_BYTES {
        return None;
    }
    serde_json::from_slice(&std::fs::read(&path).ok()?).ok()
}

/// A failure costs only the reading.
fn store(root: &Path, saved: &Saved) {
    let written = serde_json::to_vec(saved)
        .map_err(std::io::Error::other)
        .and_then(|bytes| crate::persistence::write_atomically(root, ALLOWANCE_FILE, &bytes));
    if let Err(error) = written {
        eprintln!("agentd: could not keep Muse Code's allowance reading: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `usage/changed` frame captured from Muse 1.3.0 on 2026-09-19.
    fn captured() -> Value {
        json!({"observedAtMs": 1789829900771_u64, "tier": "27681393394859588",
            "weekly": {"resetsAtMs": 1789948800000_u64, "usedPercent": 1},
            "window": {"resetsAtMs": 1789831532000_u64, "usedPercent": 4, "windowDurationMins": 300}})
    }

    #[test]
    fn subscription_usage_becomes_allowance_windows_without_the_tier() {
        let windows = allowance(&captured(), 1789829900771);
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].label, "Five hour");
        assert_eq!(windows[0].used_percent, Some(4));
        assert_eq!(windows[0].remaining_percent, Some(96));
        assert_eq!(windows[0].resets_at.as_deref(), Some("Unix 1789831532"));
        assert_eq!(windows[1].label, "Weekly");
        assert_eq!(windows[1].remaining_percent, Some(99));
        assert!(
            !serde_json::to_string(&windows)
                .unwrap()
                .contains("27681393394859588")
        );
    }

    #[test]
    fn a_measured_tier_names_the_plan_and_no_other_does() {
        let root = tempfile::tempdir().unwrap();
        // The frame of 2026-10-14, from the same account as `captured`.
        let mut today = captured();
        today["observedAtMs"] = json!(1791956209475_u64);
        today["tier"] = json!("27681527378179523");
        record(root.path(), &today);
        assert_eq!(
            last(root.path()).unwrap().plan(),
            Some("Muse Code High Usage")
        );
        assert_eq!(plan_name("27681393394859588"), None);
        // The plan the account moved to on 2026-11-23 has its own id.
        assert_eq!(
            plan_name("27681631238169137"),
            Some("Muse Code Power Usage")
        );
        // A tier that is not an id is not kept at all.
        let mut odd = captured();
        odd["observedAtMs"] = json!(1791956209999_u64);
        odd["tier"] = json!("High Usage; not an id");
        record(root.path(), &odd);
        let kept = last(root.path()).unwrap();
        assert_eq!(kept.observed_at_ms, 1791956209999);
        assert_eq!(kept.plan(), None);
        let file = std::fs::read_to_string(root.path().join(ALLOWANCE_FILE)).unwrap();
        assert!(!file.contains("not an id"), "{file}");
    }

    #[test]
    fn over_quota_leaves_nothing_and_nothing_observed_is_no_window() {
        let windows = allowance(
            &json!({"window": {"usedPercent": 130, "windowDurationMins": 120}}),
            0,
        );
        assert_eq!(windows[0].label, "2 hour");
        assert_eq!(windows[0].remaining_percent, Some(0));
        assert!(allowance(&json!({}), 0).is_empty());
        assert!(allowance(&json!({"weekly": {}}), 0).is_empty());
    }

    /// Past its reset, the five-hour window's old share says nothing about
    /// now; the weekly one, not yet reset, still reports its share.
    #[test]
    fn a_window_that_has_reset_since_has_no_share() {
        let windows = allowance(&captured(), 1789831532000);
        assert_eq!(windows[0].used_percent, None);
        assert_eq!(windows[0].remaining_percent, None);
        assert_eq!(windows[0].resets_at.as_deref(), Some("Unix 1789831532"));
        assert_eq!(windows[1].remaining_percent, Some(99));
    }

    #[test]
    fn the_newest_reading_is_kept_with_its_tier() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(last(root.path()), None);
        record(root.path(), &captured());
        let kept = last(root.path()).unwrap();
        assert_eq!(kept.observed_at_ms, 1789829900771);
        assert_eq!(kept.windows(1789829900771)[0].remaining_percent, Some(96));
        // Its tier is kept, though no plan is known by it.
        let file = std::fs::read_to_string(root.path().join(ALLOWANCE_FILE)).unwrap();
        assert!(file.contains("27681393394859588"), "{file}");
        assert_eq!(kept.plan(), None);

        let mut older = captured();
        older["observedAtMs"] = json!(1789829900000_u64);
        older["window"]["usedPercent"] = json!(50);
        record(root.path(), &older);
        assert_eq!(last(root.path()).unwrap().observed_at_ms, 1789829900771);

        let mut newer = captured();
        newer["observedAtMs"] = json!(1789829999999_u64);
        newer["window"]["usedPercent"] = json!(10);
        record(root.path(), &newer);
        let kept = last(root.path()).unwrap();
        assert_eq!(kept.windows(1789829999999)[0].used_percent, Some(10));

        // Nothing observed replaces nothing.
        record(root.path(), &json!({"observedAtMs": 1789900000000_u64}));
        assert_eq!(last(root.path()).unwrap().observed_at_ms, 1789829999999);
    }

    #[test]
    fn another_credential_drops_the_reading_and_the_same_one_keeps_it() {
        let root = tempfile::tempdir().unwrap();
        record(root.path(), &captured());
        let signed_in = credential("accountLogin", Some("person@example.com"));
        note_credential(root.path(), &signed_in);
        assert!(last(root.path()).is_some(), "kept before any check");
        note_credential(root.path(), &signed_in);
        assert!(last(root.path()).is_some(), "the same credential");
        note_credential(root.path(), &credential("envKey", Some("META_API_KEY")));
        assert_eq!(last(root.path()), None, "another credential's");

        let file = std::fs::read_to_string(root.path().join(ALLOWANCE_FILE)).unwrap();
        assert!(!file.contains("example.com"), "{file}");
        assert_ne!(
            credential("accountLogin", Some("person@example.com")),
            credential("accountLogin", Some("other@example.com"))
        );
    }
}
