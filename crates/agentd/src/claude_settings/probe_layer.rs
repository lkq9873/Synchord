//! The settings layer a short-lived Claude Code that calls no model starts
//! with (`--settings`), and the reading of its settings without that layer.
//!
//! Such a process -- the settings page's probe, the one-off `/import`, the
//! extensions page's listing and sign-in -- needs no credentials, yet on
//! starting Claude Code runs commands the person's or a project's settings
//! name. Measured on 2.1.329 (isolated home, no network, no model call): with
//! hooks off it still ran `apiKeyHelper`, and with a settings `env` turning
//! Bedrock on `awsAuthRefresh` and `awsCredentialExport` (7 s), or Vertex on
//! `gcpAuthRefresh`; a project's are a repository's commands, run on opening
//! its settings page. With each of them blank here and the three provider
//! switches cleared, none ran, the same sources were reported, and the memory
//! dialog was unchanged. Blank, not a harmless command: with
//! `"apiKeyHelper":"true"` Claude Code took its credentials to come from the
//! helper, and a signed-in Max account's `initialize` lost `/schedule`; with
//! `""` the account and its 49 commands were as without the layer.
//! `otelHeadersHelper` is blanked too: it did not run in these reads, but it
//! is the same kind of command.
use serde_json::{Map, Value};

pub(crate) const PROBE_LAYER: &str = concat!(
    r#"{"disableAllHooks":true,"apiKeyHelper":"","awsAuthRefresh":"","#,
    r#""awsCredentialExport":"","gcpAuthRefresh":"","otelHeadersHelper":"","#,
    r#""env":{"CLAUDE_CODE_USE_BEDROCK":"","CLAUDE_CODE_USE_VERTEX":"","#,
    r#""CLAUDE_CODE_USE_FOUNDRY":""}}"#
);

/// The person's own layers, highest first: managed over local over project
/// over user.
const OWN_LAYERS: [&str; 4] = [
    "policySettings",
    "localSettings",
    "projectSettings",
    "userSettings",
];

/// A `get_settings` answer as the person's own layers give it: the flag layer
/// the probe started with is taken out, and each value that layer set is in
/// effect as the highest of their layers that sets it gives it, or unset.
/// Within an object the layer set (`env`), only the members it set are.
pub(crate) fn without_probe_layer(mut reported: Value) -> Value {
    let layer: Value = serde_json::from_str(PROBE_LAYER).expect("the probe layer is JSON");
    let own: Vec<Value> = match reported.get_mut("sources").and_then(Value::as_array_mut) {
        Some(sources) => {
            sources.retain(|source| source["source"] != "flagSettings");
            OWN_LAYERS
                .iter()
                .flat_map(|name| {
                    sources
                        .iter()
                        .filter(move |source| source["source"] == *name)
                        .map(|source| source["settings"].clone())
                })
                .collect()
        }
        None => Vec::new(),
    };
    if let (Some(effective), Some(layer)) = (
        reported.get_mut("effective").and_then(Value::as_object_mut),
        layer.as_object(),
    ) {
        let own: Vec<&Value> = own.iter().collect();
        restore(effective, layer, &own);
    }
    reported
}

/// Each member `layer` set, in `effective`, as the highest of `own` that
/// sets it has it.
fn restore(effective: &mut Map<String, Value>, layer: &Map<String, Value>, own: &[&Value]) {
    for (key, set) in layer {
        if let (Some(set), Some(Value::Object(inner))) = (set.as_object(), effective.get_mut(key)) {
            let below: Vec<&Value> = own.iter().filter_map(|layer| layer.get(key)).collect();
            restore(inner, set, &below);
            if inner.is_empty() {
                effective.remove(key);
            }
            continue;
        }
        match own.iter().find_map(|layer| layer.get(key)) {
            Some(theirs) => {
                effective.insert(key.clone(), theirs.clone());
            }
            None => {
                effective.remove(key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 2.1.329's answer with the probe's flag layer (isolated home): the sources in this order, the flag layer last, its
    /// values over the person's in effect.
    #[test]
    fn the_probes_own_layer_is_not_reported_as_the_persons() {
        let layer: Value = serde_json::from_str(PROBE_LAYER).unwrap();
        let mut effective = json!({"model": "haiku", "outputStyle": "Explanatory",
            "env": {"AWS_REGION": "us-east-1"}});
        for (key, value) in layer.as_object().unwrap() {
            match value {
                Value::Object(members) => {
                    for (name, value) in members {
                        effective["env"][name] = value.clone();
                    }
                }
                value => effective[key] = value.clone(),
            }
        }
        let reported = json!({
            "effective": effective,
            "sources": [
                {"source": "userSettings", "settings": {"model": "haiku", "hooks": {},
                    "apiKeyHelper": "~/bin/key"}},
                {"source": "projectSettings", "settings": {"includeCoAuthoredBy": false,
                    "awsAuthRefresh": "aws sso login",
                    "env": {"CLAUDE_CODE_USE_BEDROCK": "1", "AWS_REGION": "us-east-1"}}},
                {"source": "localSettings", "settings": {"outputStyle": "Explanatory"}},
                {"source": "flagSettings", "settings": layer},
            ]
        });
        let own = without_probe_layer(reported.clone());
        assert_eq!(own["sources"].as_array().unwrap().len(), 3);
        let effective = &own["effective"];
        assert!(effective.get("disableAllHooks").is_none(), "{effective}");
        assert!(effective.get("gcpAuthRefresh").is_none(), "{effective}");
        assert!(effective.get("otelHeadersHelper").is_none(), "{effective}");
        assert_eq!(effective["model"], "haiku");
        assert_eq!(effective["apiKeyHelper"], "~/bin/key");
        assert_eq!(effective["awsAuthRefresh"], "aws sso login");
        assert_eq!(
            effective["env"],
            json!({"AWS_REGION": "us-east-1", "CLAUDE_CODE_USE_BEDROCK": "1"})
        );

        // A layer of the person's own that turns hooks off still does.
        let mut theirs = reported.clone();
        theirs["sources"][1]["settings"]["disableAllHooks"] = json!(true);
        theirs["sources"][2]["settings"]["disableAllHooks"] = json!(false);
        let theirs = without_probe_layer(theirs);
        // Local over project.
        assert_eq!(theirs["effective"]["disableAllHooks"], false);
        let mut managed = reported.clone();
        managed["sources"]
            .as_array_mut()
            .unwrap()
            .push(json!({"source": "policySettings", "settings": {"disableAllHooks": true}}));
        managed["sources"][0]["settings"]["disableAllHooks"] = json!(false);
        assert_eq!(
            without_probe_layer(managed)["effective"]["disableAllHooks"],
            true
        );

        // An `env` only the layer set is not reported at all.
        let mut bare = reported;
        bare["sources"][1]["settings"]
            .as_object_mut()
            .unwrap()
            .remove("env");
        bare["effective"]["env"]
            .as_object_mut()
            .unwrap()
            .remove("AWS_REGION");
        assert!(without_probe_layer(bare)["effective"].get("env").is_none());
    }
}
