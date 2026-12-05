//! The account catalog Grok Build sends as `_x.ai/models/update`.
//!
//! `initialize` and `session/new` list only part of it. The last complete
//! notice is kept here, under the installed version, so the start page and a
//! new conversation can offer it before the next notice arrives. A different
//! installed version is not this catalog. The next complete notice replaces
//! what was kept.

use std::path::Path;

use serde_json::{Value, json};

use crate::persistence;

const FILE: &str = "grok-model-catalog.json";
/// A catalog is a few dozen models. A file far past that is not one.
const MAX_BYTES: u64 = 1024 * 1024;

/// `1.0.70` from `grok 1.0.70 (hash) [stable]` or from `agentVersion`.
/// The channel bracket is not part of the version: the same bytes print
/// `[stable]` or `[alpha]` depending on the home.
pub(crate) fn version_key(version: &str) -> Option<String> {
    let bytes = version.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index].is_ascii_digit()
            && (index == 0 || !bytes[index - 1].is_ascii_digit())
            && let Some(end) = semver_end(bytes, index)
        {
            return Some(version[index..end].to_owned());
        }
        index += 1;
    }
    None
}

fn semver_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut index = start;
    for part in 0..3 {
        if part > 0 {
            if index >= bytes.len() || bytes[index] != b'.' {
                return None;
            }
            index += 1;
        }
        let part_start = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        if index == part_start {
            return None;
        }
    }
    Some(index)
}

/// Two window sizes is the complete account catalog. `session/new` has none.
fn is_complete(models: &[Value]) -> bool {
    !models.is_empty()
        && models.iter().any(|model| {
            model
                .pointer("/_meta/contextWindows")
                .and_then(Value::as_array)
                .is_some_and(|windows| windows.len() >= 2)
        })
}

/// Keep this complete notice for the installed version. A partial list is
/// not stored, so it cannot replace a complete one. An equal catalog is
/// left as it is.
pub(crate) fn remember(root: &Path, installed_version: &str, available_models: &[Value]) {
    let Some(version) = version_key(installed_version) else {
        return;
    };
    if !is_complete(available_models) {
        return;
    }
    let stored = json!({
        "version": version,
        "availableModels": available_models,
    });
    if read_file(root).as_ref() == Some(&stored) {
        return;
    }
    let bytes = match serde_json::to_vec_pretty(&stored) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("agentd: could not store Grok Build's model catalog: {error}");
            return;
        }
    };
    if let Err(error) = persistence::write_atomically(root, FILE, &bytes) {
        eprintln!("agentd: could not store Grok Build's model catalog: {error}");
    }
}

/// The catalog kept for this installed version, when it is still complete.
pub(crate) fn load(root: &Path, installed_version: &str) -> Option<Vec<Value>> {
    let version = version_key(installed_version)?;
    let stored = read_file(root)?;
    if stored.get("version").and_then(Value::as_str) != Some(version.as_str()) {
        return None;
    }
    let models = stored
        .get("availableModels")
        .and_then(Value::as_array)?
        .clone();
    is_complete(&models).then_some(models)
}

fn read_file(root: &Path) -> Option<Value> {
    let path = root.join(FILE);
    let metadata = std::fs::symlink_metadata(&path).ok()?;
    if metadata.file_type().is_symlink() || !metadata.is_file() || metadata.len() > MAX_BYTES {
        return None;
    }
    serde_json::from_slice(&std::fs::read(&path).ok()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(id: &str, description: &str, windows: bool) -> Value {
        let mut meta = json!({
            "reasoningEfforts": [
                {"value": "low", "label": "Low"},
                {"value": "high", "label": "High"}
            ]
        });
        if windows {
            meta["contextWindows"] = json!([256000, 500000]);
            meta["totalContextTokens"] = json!(256000);
        }
        json!({"modelId": id, "name": id, "description": description, "_meta": meta})
    }

    #[test]
    fn remembered_grok_version_is_the_installed_number() {
        assert_eq!(
            version_key("grok 1.0.70 (f50904eaee6c) [stable]").as_deref(),
            Some("1.0.70")
        );
        assert_eq!(version_key("1.0.70").as_deref(), Some("1.0.70"));
        assert_eq!(
            version_key("grok 1.0.70 (f50904eaee6c)").as_deref(),
            Some("1.0.70")
        );
        assert_eq!(version_key("unknown"), None);
        assert_eq!(version_key("256000"), None);
    }

    #[test]
    fn remembered_grok_catalog_follows_the_installed_version() {
        let root = tempfile::tempdir().unwrap();
        let fast = "Fast variant. 2x the price.";
        let complete = vec![
            model("grok-4.7", "Frontier", true),
            model("grok-4.7-build-fast", fast, true),
            model("grok-4.6", "", true),
            model("grok-4.5", "", true),
        ];
        remember(root.path(), "grok 1.0.62 (old) [stable]", &complete);
        let for_old = load(root.path(), "1.0.62").unwrap();
        assert_eq!(for_old[1]["description"], fast);
        assert!(load(root.path(), "grok 1.0.70 (f50904eaee6c) [stable]").is_none());

        remember(root.path(), "1.0.70", &complete);
        let kept = load(root.path(), "grok 1.0.70 (hash) [alpha]").unwrap();
        assert_eq!(kept.len(), 4);
        assert_eq!(kept[1]["modelId"], "grok-4.7-build-fast");
        assert_eq!(kept[1]["description"], fast);
        assert!(load(root.path(), "1.0.62").is_none());

        let partial = vec![model("grok-4.6", "", false), model("grok-4.5", "", false)];
        remember(root.path(), "1.0.70", &partial);
        let still = load(root.path(), "1.0.70").unwrap();
        assert_eq!(still[0]["modelId"], "grok-4.7");

        let narrowed = vec![
            model("grok-4.7", "Frontier", true),
            model("grok-4.5", "", true),
        ];
        remember(root.path(), "1.0.70", &narrowed);
        let replaced = load(root.path(), "1.0.70").unwrap();
        assert_eq!(replaced.len(), 2);
        assert!(
            replaced
                .iter()
                .all(|model| model["modelId"] != "grok-4.7-build-fast")
        );
    }
}
