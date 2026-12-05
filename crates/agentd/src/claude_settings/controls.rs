//! Claude Code's Auto classifier and native sandbox settings.

use serde_json::{Map, Value};
use synchord_protocol::{ClaudeSettingField, ClaudeSettingKey, ClaudeSettingScope};

use super::field;

pub(super) fn auto_mode() -> ClaudeSettingKey {
    use ClaudeSettingScope::{Local, User};
    object(
        "autoMode",
        "Natural-language rules for Claude Code's Auto permission mode. Include $defaults in a list to retain its built-in rules.",
        vec![User, Local],
        vec![
            field(
                "environment",
                "string_list",
                "Trusted infrastructure and environments the classifier should recognize.",
            ),
            field(
                "allow",
                "string_list",
                "Exceptions to the classifier's soft blocks.",
            ),
            field(
                "soft_deny",
                "string_list",
                "Block these actions unless there is explicit user intent or an allow exception.",
            ),
            field(
                "hard_deny",
                "string_list",
                "Block these actions even when explicitly requested.",
            ),
            field(
                "classifyAllShell",
                "boolean",
                "Review Bash and PowerShell commands in Auto mode even when a narrow shell allow rule matches.",
            ),
        ],
    )
}

pub(super) fn sandbox() -> ClaudeSettingKey {
    use ClaudeSettingScope::{Local, Project, User};
    object(
        "sandbox",
        "Claude Code's native Bash sandbox. Linux and WSL2 require bubblewrap and socat.",
        vec![User, Project, Local],
        vec![
            field(
                "enabled",
                "boolean",
                "Enable native Bash sandboxing on supported hosts.",
            ),
            field(
                "autoAllowBashIfSandboxed",
                "boolean",
                "Automatically allow Bash commands that run inside the sandbox.",
            ),
            field(
                "allowUnsandboxedCommands",
                "boolean",
                "Allow Claude Code to request running a command outside the sandbox.",
            ),
            field(
                "failIfUnavailable",
                "boolean",
                "Require the sandbox when it is enabled and refuse commands if it is unavailable.",
            ),
            field(
                "excludedCommands",
                "string_list",
                "Command patterns to run outside the sandbox.",
            ),
            group(
                "filesystem",
                "object",
                "Filesystem read and write rules for sandboxed commands.",
                vec![
                    field("allowRead", "string_list", "Paths the sandbox can read."),
                    field("denyRead", "string_list", "Paths the sandbox cannot read."),
                    field("allowWrite", "string_list", "Paths the sandbox can write."),
                    field(
                        "denyWrite",
                        "string_list",
                        "Paths the sandbox cannot write.",
                    ),
                    field(
                        "disabled",
                        "boolean",
                        "Turn off filesystem isolation. Claude Code honors this in user settings when managed policy permits it.",
                    ),
                ],
            ),
            group(
                "network",
                "object",
                "Network access and proxy settings for sandboxed commands.",
                vec![
                    field(
                        "allowedDomains",
                        "string_list",
                        "Allowed domains and IP addresses, with an optional :port.",
                    ),
                    field(
                        "deniedDomains",
                        "string_list",
                        "Blocked domains and IP addresses, with an optional :port.",
                    ),
                    field(
                        "allowUnixSockets",
                        "string_list",
                        "Unix socket paths the sandbox can reach where individual paths are supported.",
                    ),
                    field(
                        "allowAllUnixSockets",
                        "boolean",
                        "Allow access to all Unix sockets.",
                    ),
                    field(
                        "allowLocalBinding",
                        "boolean",
                        "On macOS, allow local network binding and direct localhost access.",
                    ),
                    field(
                        "strictAllowlist",
                        "boolean",
                        "In user settings, block domains outside the allowlist without asking.",
                    ),
                    field(
                        "httpProxyPort",
                        "integer",
                        "Local port of an external HTTP proxy that filters sandbox traffic.",
                    ),
                    field(
                        "socksProxyPort",
                        "integer",
                        "Local port of an external SOCKS proxy that filters sandbox traffic.",
                    ),
                    group(
                        "tlsTerminate",
                        "object",
                        "Enable TLS termination by the sandbox proxy in user settings. An empty object uses an ephemeral certificate authority.",
                        vec![
                            field(
                                "caCertPath",
                                "string",
                                "Path to a custom certificate authority certificate.",
                            ),
                            field(
                                "caKeyPath",
                                "string",
                                "Path to the custom certificate authority's private key.",
                            ),
                        ],
                    ),
                ],
            ),
            group(
                "credentials",
                "object",
                "Protect credential files and environment variables. Claude Code honors mask entries in user settings.",
                vec![
                    credential(
                        "files",
                        "path",
                        "File path to hide or mask inside the sandbox.",
                    ),
                    credential(
                        "envVars",
                        "name",
                        "Environment variable name to hide or mask inside the sandbox.",
                    ),
                ],
            ),
        ],
    )
}

fn object(
    key: &str,
    description: &str,
    scopes: Vec<ClaudeSettingScope>,
    fields: Vec<ClaudeSettingField>,
) -> ClaudeSettingKey {
    ClaudeSettingKey {
        key: key.to_owned(),
        kind: "object".into(),
        description: description.to_owned(),
        default_value: None,
        choices: Vec::new(),
        scopes,
        fields,
    }
}

fn group(
    key: &str,
    kind: &str,
    description: &str,
    fields: Vec<ClaudeSettingField>,
) -> ClaudeSettingField {
    ClaudeSettingField {
        fields: Some(fields),
        ..field(key, kind, description)
    }
}

fn credential(key: &str, index: &str, description: &str) -> ClaudeSettingField {
    group(
        key,
        "object_list",
        description,
        vec![
            ClaudeSettingField {
                required: Some(true),
                ..field(index, "string", description)
            },
            ClaudeSettingField {
                choices: Some(vec!["deny".into(), "mask".into()]),
                required: Some(true),
                ..field(
                    "mode",
                    "enum",
                    "Deny access or substitute a placeholder for the credential.",
                )
            },
            field(
                "injectHosts",
                "string_list",
                "Hosts where the proxy may substitute the real credential.",
            ),
            field(
                "extract",
                "string",
                "Pattern with a capture group for the credential value.",
            ),
        ],
    )
}

pub(super) fn valid_object(fields: &[ClaudeSettingField], value: &Map<String, Value>) -> bool {
    fields
        .iter()
        .filter(|field| field.required == Some(true))
        .all(|field| value.contains_key(&field.key))
        && value.iter().all(|(key, value)| {
            fields
                .iter()
                .find(|field| field.key == *key)
                .is_some_and(|field| valid_field(field, value))
        })
}

fn valid_text(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|text| text.len() <= 4096 && !text.contains('\0'))
}

fn valid_field(field: &ClaudeSettingField, value: &Value) -> bool {
    let children = field.fields.as_deref().unwrap_or_default();
    match field.kind.as_str() {
        "boolean" => value.is_boolean(),
        "string" => {
            valid_text(value)
                && (field.required != Some(true)
                    || value.as_str().is_some_and(|text| !text.trim().is_empty()))
        }
        "integer" => value
            .as_u64()
            .is_some_and(|port| (1..=65535).contains(&port)),
        "enum" => value.as_str().is_some_and(|text| {
            field
                .choices
                .as_deref()
                .unwrap_or_default()
                .iter()
                .any(|choice| choice == text)
        }),
        "string_list" => value
            .as_array()
            .is_some_and(|list| list.len() <= 256 && list.iter().all(valid_text)),
        "object" => value
            .as_object()
            .is_some_and(|object| valid_object(children, object)),
        "object_list" => value.as_array().is_some_and(|list| {
            list.len() <= 256
                && list.iter().all(|item| {
                    item.as_object()
                        .is_some_and(|object| valid_object(children, object))
                })
        }),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn accepts_the_verified_nested_settings_and_refuses_mistyped_fields() {
        let check = |entry, value| super::super::checked_value(&entry, &value);
        assert!(
            check(
                auto_mode(),
                json!({"allow":["$defaults", "Permit fixture"], "classifyAllShell":true})
            )
            .is_ok()
        );
        assert!(
            check(
                sandbox(),
                json!({
                    "network":{"allowedDomains":["example.invalid:443"], "tlsTerminate":{}},
                    "credentials":{"files":[{"path":"./fixture", "mode":"deny"}]},
                })
            )
            .is_ok()
        );
        for bad in [
            json!({"network":{"allowedDomains":"example.invalid"}}),
            json!({"network":{"socksProxyPort":65536}}),
            json!({"credentials":{"envVars":[{"name":"PLACEHOLDER", "mode":"show"}]}}),
            json!({"credentials":{"files":[{"mode":"mask"}]}}),
            json!({"filesystem":{"typo":["."]}}),
        ] {
            assert!(check(sandbox(), bad).is_err());
        }
    }
}
