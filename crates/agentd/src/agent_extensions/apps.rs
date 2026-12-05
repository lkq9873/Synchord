//! Codex's apps: the connectors its ChatGPT account connects,
//! which a plugin may bring. `app/installed` lists them with their effective
//! switch, `app/read` names them, says what they do and lists their tools,
//! and `[apps."<id>"] enabled` in config.toml switches one. Measured on
//! 0.158.0: with a ChatGPT sign-in both answered at once (seven apps, their
//! tools included, in 0.3 s); without one the list is empty.

use serde_json::{Value, json};
use synchord_protocol::{
    AgentKind, AppSignIn, ExtensionEntry, ExtensionKind as Kind, ExtensionSection, ExtensionTool,
    RpcClient,
};

use super::{ENTRY_LIMIT, INVALID, failed, field, management, probe, ready};

const SOURCE: &str = "Codex app/installed";

pub(super) async fn codex(rpc: Result<&RpcClient, String>) -> ExtensionSection {
    let rpc = match rpc {
        Ok(rpc) => rpc,
        Err(error) => return failed(Kind::Apps, SOURCE, error),
    };
    let installed = match probe::rpc_call(rpc, "app/installed", json!({})).await {
        Ok(installed) => installed,
        Err(error) => return failed(Kind::Apps, SOURCE, error),
    };
    let ids: Vec<&str> = installed["apps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|app| app["id"].as_str())
        .take(100)
        .collect();
    // Names, descriptions and tools; without them each app keeps the name
    // its tools carry.
    let read = if ids.is_empty() {
        None
    } else {
        probe::rpc_call(
            rpc,
            "app/read",
            json!({"appIds": ids, "includeTools": true}),
        )
        .await
        .ok()
    };
    section(&installed, read.as_ref())
}

pub(super) fn section(installed: &Value, read: Option<&Value>) -> ExtensionSection {
    let Some(apps) = installed["apps"].as_array() else {
        return failed(Kind::Apps, SOURCE, INVALID.into());
    };
    let details = |id: &str| {
        read.and_then(|read| read["apps"].as_array())
            .into_iter()
            .flatten()
            .find(|app| app["id"] == id)
    };
    let mut entries = Vec::new();
    for app in apps {
        if entries.len() > ENTRY_LIMIT {
            break;
        }
        let (Some(id), Some(enabled)) = (field(app, "id", 256), app["enabled"].as_bool()) else {
            continue;
        };
        let detail = details(&id);
        let status = if enabled { "enabled" } else { "disabled" };
        entries.push(ExtensionEntry {
            name: detail
                .and_then(|detail| field(detail, "name", 256))
                .or_else(|| field(app, "runtimeName", 256))
                .unwrap_or_else(|| id.clone()),
            description: detail.and_then(|detail| field(detail, "description", 768)),
            status: Some(status.into()),
            scope: None,
            version: None,
            management: management::from_row(AgentKind::Codex, Kind::Apps, app, Some(status)),
            tools: detail.map(tools).unwrap_or_default(),
            failure: None,
        });
    }
    ready(Kind::Apps, SOURCE, entries)
}

/// An app's tools as `app/read` summarizes them: each name, with its
/// description's first line.
fn tools(app: &Value) -> Vec<ExtensionTool> {
    app["toolSummaries"]
        .as_array()
        .into_iter()
        .flatten()
        .take(200)
        .filter_map(|tool| {
            Some(ExtensionTool {
                name: field(tool, "name", 128)?,
                description: field(tool, "description", 4096).and_then(|text| {
                    text.lines()
                        .map(str::trim)
                        .find(|line| !line.is_empty())
                        .map(|line| line.chars().take(300).collect())
                }),
            })
        })
        .collect()
}

/// The apps a plugin install says its user has to sign in to, each with the
/// page where they connect it, when that is a plain web address.
pub(super) fn sign_in_needed(answer: &Value) -> Vec<AppSignIn> {
    answer["appsNeedingAuth"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|app| {
            Some(AppSignIn {
                name: field(app, "name", 128)?,
                url: super::sign_in::url(&app["installUrl"]),
            })
        })
        .take(32)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_apps_are_named_described_and_switched() {
        let installed = json!({"apps": [
            {"id": "connector_github", "runtimeName": "GitHub", "enabled": true, "callable": true},
            {"id": "connector_mail", "runtimeName": "Mail runtime", "enabled": false, "callable": false},
            {"id": "connector_bare", "enabled": true, "callable": true},
            {"runtimeName": "no id", "enabled": true}
        ]});
        let read = json!({"apps": [
            {"id": "connector_github", "name": "GitHub", "description": "Access repositories.\nMore.", "installUrl": "https://chatgpt.com/apps/github",
             "toolSummaries": [{"name": "search_issues", "description": "Search issues.\nDetails.", "isEnabled": true, "isReadOnly": true}]}
        ], "missingAppIds": ["connector_mail"]});
        let listed = section(&installed, Some(&read));
        let rows: Vec<_> = listed
            .entries
            .iter()
            .map(|entry| {
                (
                    entry.name.as_str(),
                    entry.status.as_deref(),
                    entry.management.as_ref().map(|m| m.actions.clone()),
                )
            })
            .collect();
        use synchord_protocol::ExtensionAction::{Disable, Enable};
        assert_eq!(
            rows,
            [
                ("GitHub", Some("enabled"), Some(vec![Disable])),
                ("Mail runtime", Some("disabled"), Some(vec![Enable])),
                ("connector_bare", Some("enabled"), Some(vec![Disable])),
            ]
        );
        assert_eq!(
            listed.entries[0].description.as_deref(),
            Some("Access repositories.\nMore.")
        );
        assert_eq!(
            listed.entries[0].tools,
            [ExtensionTool {
                name: "search_issues".into(),
                description: Some("Search issues.".into())
            }]
        );
        assert!(section(&json!({}), None).entries.is_empty());
    }

    #[test]
    fn a_plugin_install_says_where_to_connect_each_app() {
        let answer = json!({"appsNeedingAuth": [
            {"id": "a", "name": "Linear", "installUrl": "https://chatgpt.com/apps/linear/a"},
            {"id": "b", "name": "Local", "installUrl": "file:///etc/passwd"},
            {"id": "c", "name": "Plain"}
        ], "authPolicy": "ON_INSTALL"});
        assert_eq!(
            sign_in_needed(&answer),
            [
                AppSignIn {
                    name: "Linear".into(),
                    url: Some("https://chatgpt.com/apps/linear/a".into())
                },
                AppSignIn {
                    name: "Local".into(),
                    url: None
                },
                AppSignIn {
                    name: "Plain".into(),
                    url: None
                },
            ]
        );
    }
}
