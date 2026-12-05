//! Muse Code's own settings that Synchord offers: every key of its
//! settings schema, contributor mode among them.
//!
//! Muse Code 1.4.6 (catalog of 2026-10-12) hides each model's `-contributor`
//! twin from `model/list` and switches between the two with one setting,
//! `contributor_mode_enabled`, which its `/settings` changes. Measured
//! 2026-10-13 with the setting on: an MSP session started on
//! `muse-spark-1.2` sent its request as `muse-spark-1.2-contributor`, and a
//! twin's id set explicitly is still accepted and runs as itself.
//!
//! On 1.4.24 the schema names ten keys (measured in an isolated home,
//! `settings/readSchema`): `model`, `provider`, `reasoning_effort`,
//! `contributor_mode_enabled`, `permissions.default_profile`,
//! `run.system_prompt_append`, `run.workflow_trigger_mode`,
//! `tools.artifact.enabled`, `tools.web_fetch.enabled` and
//! `tools.web_search.mode`. Eight are writable through the settings
//! service; `model` and `provider` are refused as `is not writable as
//! given` for every value tried, so they are listed with that note and a
//! write is still forwarded for Muse to judge.
//!
//! Settings are read and written through a short-lived `muse serve` with
//! the experimental API (`settings/readSchema`, `settings/read`,
//! `settings/writeValue`), so Muse validates and locks its own file; the
//! conversation's host is not asked.
use std::{collections::BTreeMap, path::Path, process::Stdio, time::Duration};

use serde_json::{Value, json};
use synchord_protocol::{MuseSettingKey, RpcClient, RpcTransportError, connect_rpc};
use tokio::{process::Command, time::timeout};

use crate::process_tree::ProcessTree;

pub(crate) const CONTRIBUTOR_MODE: &str = "contributor_mode_enabled";
const SETTINGS_TIMEOUT: Duration = Duration::from_secs(20);

/// Keys Muse's settings service lists but refuses to write on 1.4.24
/// (measured in an isolated home: `model` and `provider`, any value,
/// including clearing). Listed so the interface can say why before a
/// write is tried; the write itself is still forwarded.
const NOT_WRITABLE_NOTE: &str = "Muse Code 1.4.24 does not accept this key through its settings service; choose it per conversation or in Muse Code's own terminal.";

/// Every key Muse's schema names with the values now in effect.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SettingsSnapshot {
    pub keys: Vec<MuseSettingKey>,
    pub values: BTreeMap<String, Value>,
}

impl SettingsSnapshot {
    /// Contributor mode, where this Muse has the setting at all.
    pub(crate) fn contributor_mode(&self) -> Option<bool> {
        self.keys
            .iter()
            .any(|key| key.key == CONTRIBUTOR_MODE)
            .then(|| {
                self.values
                    .get(CONTRIBUTOR_MODE)
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
            })
    }
}

/// The schema's keys in the order Muse names them. An older Muse serves
/// no schema at all; its keys are then empty, not invented.
fn schema_keys(schema: &Value) -> Vec<MuseSettingKey> {
    let Some(keys) = schema.get("keys").and_then(Value::as_object) else {
        return Vec::new();
    };
    keys.iter()
        .map(|(key, row)| {
            let not_writable = matches!(key.as_str(), "model" | "provider");
            MuseSettingKey {
                kind: row
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("string")
                    .to_owned(),
                writable: !not_writable,
                note: not_writable.then(|| NOT_WRITABLE_NOTE.to_owned()),
                choices: row
                    .get("enum")
                    .and_then(Value::as_array)
                    .map(|values| {
                        values
                            .iter()
                            .filter_map(|value| value.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default(),
                hidden: row.get("hidden").and_then(Value::as_bool).unwrap_or(false),
                key: key.clone(),
            }
        })
        .collect()
}

fn read_values(read: &Value) -> BTreeMap<String, Value> {
    read.get("values")
        .and_then(Value::as_object)
        .map(|values| {
            values
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        })
        .unwrap_or_default()
}

async fn read_snapshot(rpc: &RpcClient) -> Result<SettingsSnapshot, String> {
    let schema = rpc
        .call("settings/readSchema", json!({}))
        .await
        .map_err(|error| refusal("read", error))?;
    let read = rpc
        .call("settings/read", json!({}))
        .await
        .map_err(|error| refusal("read", error))?;
    Ok(SettingsSnapshot {
        keys: schema_keys(&schema),
        values: read_values(&read),
    })
}

/// Every setting Muse offers, with the values now in effect.
pub(crate) async fn read_settings(path: &Path) -> Result<SettingsSnapshot, String> {
    with_settings_host(path, |rpc| async move { read_snapshot(&rpc).await }).await
}

/// Writes one schema key (`None` clears it to Muse's fallback) and answers
/// the whole reading after the write. A key the schema does not name is
/// refused here; any other refusal is Muse's own, said as it said it.
pub(crate) async fn write_setting(
    path: &Path,
    key: &str,
    value: Option<Value>,
) -> Result<SettingsSnapshot, String> {
    let key = key.to_owned();
    with_settings_host(path, |rpc| async move {
        let before = read_snapshot(&rpc).await?;
        if !before.keys.iter().any(|row| row.key == key) {
            return Err(format!(
                "Muse Code has no setting named {key} for Synchord to change."
            ));
        }
        rpc.call(
            "settings/writeValue",
            json!({"keyPath": key, "value": value}),
        )
        .await
        .map_err(|error| refusal("change", error))?;
        read_snapshot(&rpc).await
    })
    .await
}

/// Switches contributor mode and answers what Muse holds after the write.
pub(crate) async fn set_contributor_mode(path: &Path, on: bool) -> Result<Option<bool>, String> {
    with_settings_host(path, |rpc| async move {
        if !offers_contributor_mode(&rpc).await? {
            return Err("This version of Muse Code has no contributor mode.".to_owned());
        }
        let written = rpc
            .call(
                "settings/writeValue",
                json!({"keyPath": CONTRIBUTOR_MODE, "value": on}),
            )
            .await
            .map_err(|error| refusal("change", error))?;
        Ok(Some(
            written
                .get("effectiveValue")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        ))
    })
    .await
}

/// Whether Muse's settings schema names the key; an older Muse does not.
async fn offers_contributor_mode(rpc: &RpcClient) -> Result<bool, String> {
    let schema = rpc
        .call("settings/readSchema", json!({}))
        .await
        .map_err(|error| refusal("read", error))?;
    Ok(schema
        .get("keys")
        .and_then(|keys| keys.get(CONTRIBUTOR_MODE))
        .is_some())
}

fn refusal(what: &str, error: RpcTransportError) -> String {
    match error {
        RpcTransportError::Remote { message, .. } => {
            format!("Muse Code did not {what} its settings: {message}")
        }
        _ => format!("Muse Code did not {what} its settings."),
    }
}

async fn with_settings_host<F, Fut, T>(path: &Path, run: F) -> Result<T, String>
where
    F: FnOnce(RpcClient) -> Fut,
    Fut: std::future::Future<Output = Result<T, String>>,
{
    let mut child = ProcessTree::spawn(
        Command::new(path)
            .arg("serve")
            .env("MUSE_NO_AUTO_UPDATE", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
    )
    .map_err(|error| format!("Muse Code did not start: {error}"))?;
    let (Some(stdin), Some(stdout)) = (child.stdin(), child.stdout()) else {
        child.start_kill();
        return Err("Muse Code did not start.".to_owned());
    };
    let (rpc, mut inbox) = connect_rpc(stdout, stdin);
    tokio::spawn(async move { while inbox.recv().await.is_some() {} });
    let result = timeout(SETTINGS_TIMEOUT, async {
        // SS1.4.1: the client name is a machine identifier; a hyphen is refused.
        rpc.call(
            "initialize",
            json!({
                "clientInfo": {"name": "synchord", "version": env!("CARGO_PKG_VERSION")},
                "capabilities": {"experimentalApi": true}
            }),
        )
        .await
        .map_err(|_| "Muse Code did not answer.".to_owned())?;
        rpc.notify("initialized", json!({}))
            .await
            .map_err(|_| "Muse Code did not answer.".to_owned())?;
        run(rpc.clone()).await
    })
    .await
    .unwrap_or_else(|_| Err("Muse Code did not answer in time.".to_owned()));
    // Muse exits once its input closes; the group goes if it has not.
    rpc.close().await;
    if timeout(Duration::from_secs(2), child.wait()).await.is_err() {
        child.start_kill();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_absent_value_is_muses_fallback_off() {
        let keys = schema_keys(&json!({"keys": {
            "contributor_mode_enabled": {"type": "boolean", "hidden": true},
            "model": {"type": "string"},
        }}));
        let snapshot = |values: Value| SettingsSnapshot {
            keys: keys.clone(),
            values: read_values(&values),
        };
        assert_eq!(
            snapshot(json!({"values": {"contributor_mode_enabled": true}})).contributor_mode(),
            Some(true)
        );
        assert_eq!(
            snapshot(json!({"values": {"model": "muse-wonder-1.0"}})).contributor_mode(),
            Some(false)
        );
        assert_eq!(SettingsSnapshot::default().contributor_mode(), None);
    }

    /// The 1.4.24 schema (isolated home): ten keys, two of them
    /// listed but not writable through the settings service.
    #[test]
    fn the_whole_schema_is_listed_with_its_choices() {
        let keys = schema_keys(&json!({"keys": {
            "contributor_mode_enabled": {"type": "boolean", "hidden": true},
            "model": {"type": "string"},
            "provider": {"type": "string"},
            "reasoning_effort": {"type": "string", "enum": ["minimal", "low"]},
            "tools.web_search.mode": {"type": "string", "enum": ["client", "off"]},
        }}));
        assert_eq!(keys.len(), 5);
        let contributor = &keys[0];
        assert_eq!(contributor.key, "contributor_mode_enabled");
        assert_eq!(contributor.kind, "boolean");
        assert!(contributor.writable && contributor.hidden);
        for key in ["model", "provider"] {
            let row = keys.iter().find(|row| row.key == key).unwrap();
            assert!(!row.writable, "{key}");
            assert!(row.note.as_deref().unwrap().contains("1.4.24"));
        }
        let effort = keys
            .iter()
            .find(|row| row.key == "reasoning_effort")
            .unwrap();
        assert_eq!(effort.choices, ["minimal", "low"]);
        assert!(schema_keys(&json!({})).is_empty());

        let snapshot = SettingsSnapshot {
            keys: keys.clone(),
            values: read_values(&json!({"values": {"reasoning_effort": "low"}})),
        };
        assert_eq!(snapshot.contributor_mode(), Some(false));
        assert_eq!(snapshot.values.get("reasoning_effort"), Some(&json!("low")));
    }
}
