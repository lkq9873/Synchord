//! Codex's `/experimental` ("toggle experimental features"): the features in
//! beta, as `experimentalFeature/list` reports them (those with a display
//! name; 3 of 154 in 0.160.0), switched in config.toml's `[features]`.
//! Measured offline on 2026-10-05 (a local measurement):
//! `experimentalFeature/enablement/set` updated none of them, while writing
//! `features.<name>` through `config/batchWrite` with `reloadUserConfig` did,
//! at once, as Codex's own `/experimental` saves them.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use synchord_protocol::{ExperimentalFeature, RpcClient};

use super::CodexSession;

/// Pages read at most.
const PAGES: usize = 20;

fn feature(value: &Value) -> Option<ExperimentalFeature> {
    let text = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(|text| crate::tool_text::truncate_line(text, 600))
    };
    if value.get("stage").and_then(Value::as_str) != Some("beta") {
        return None;
    }
    Some(ExperimentalFeature {
        name: text("name")?,
        display_name: text("displayName")?,
        description: text("description"),
        announcement: text("announcement"),
        enabled: value.get("enabled")?.as_bool()?,
        default_enabled: value
            .get("defaultEnabled")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

impl CodexSession {
    pub(crate) async fn experimental_features(&self) -> Result<Vec<ExperimentalFeature>, String> {
        list(&self.rpc, Some(self.native_thread_id.as_ref())).await
    }

    /// Features switched in config.toml, then listed again.
    pub(crate) async fn set_experimental_features(
        &self,
        enablement: BTreeMap<String, bool>,
    ) -> Result<Vec<ExperimentalFeature>, String> {
        set(&self.rpc, Some(self.native_thread_id.as_ref()), enablement).await
    }
}

/// The features in beta, as the app-server lists them, for a thread or for
/// none: the list is the person's configuration's either way.
pub(crate) async fn list(
    rpc: &RpcClient,
    thread: Option<&str>,
) -> Result<Vec<ExperimentalFeature>, String> {
    let mut features = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..PAGES {
        let page = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            rpc.call(
                "experimentalFeature/list",
                json!({"threadId": thread, "cursor": cursor}),
            ),
        )
        .await
        .map_err(|_| "Codex did not list its experimental features in time.".to_owned())?
        .map_err(|error| format!("Codex could not list its experimental features: {error}"))?;
        features.extend(
            page.get("data")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(feature),
        );
        cursor = page
            .get("nextCursor")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if cursor.is_none() {
            break;
        }
    }
    Ok(features)
}

/// Features switched in config.toml through the app-server, then listed again.
pub(crate) async fn set(
    rpc: &RpcClient,
    thread: Option<&str>,
    enablement: BTreeMap<String, bool>,
) -> Result<Vec<ExperimentalFeature>, String> {
    let offered: Vec<String> = list(rpc, thread)
        .await?
        .into_iter()
        .map(|feature| feature.name)
        .collect();
    if let Some(unknown) = enablement.keys().find(|name| !offered.contains(name)) {
        return Err(format!(
            "Codex offers no experimental feature named {unknown}."
        ));
    }
    let edits: Vec<Value> = enablement
        .iter()
        .map(|(name, enabled)| {
            json!({"keyPath": format!("features.{name}"), "value": enabled, "mergeStrategy": "replace"})
        })
        .collect();
    if !edits.is_empty() {
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            rpc.call(
                "config/batchWrite",
                json!({"edits": edits, "reloadUserConfig": true}),
            ),
        )
        .await
        .map_err(|_| {
            "Codex did not save the features in time; they may already be saved.".to_owned()
        })?
        .map_err(|error| format!("Codex could not save the features: {error}"))?;
    }
    list(rpc, thread).await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Entries as Codex 0.160.0 listed them.
    #[test]
    fn only_features_in_beta_are_offered() {
        let beta = json!({"name": "prevent_idle_sleep", "stage": "beta", "enabled": false, "defaultEnabled": false,
                          "displayName": "Prevent sleep while running", "description": "Keep the computer awake.", "announcement": ""});
        let offered = feature(&beta).unwrap();
        assert_eq!(offered.display_name, "Prevent sleep while running");
        assert_eq!(offered.announcement, None);
        for other in [
            json!({"name": "goals", "stage": "stable", "enabled": true, "defaultEnabled": true, "displayName": null}),
            json!({"name": "artifact", "stage": "underDevelopment", "enabled": false, "defaultEnabled": false, "displayName": null}),
            json!({"name": "unnamed", "stage": "beta", "enabled": false, "defaultEnabled": false, "displayName": null}),
        ] {
            assert_eq!(feature(&other), None);
        }
    }
}
