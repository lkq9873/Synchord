use serde_json::{Map, Value};
use synchord_protocol::{SessionConfigChoice, SessionConfigOption, SessionEventKind};

/// Captured on resume, never inferred from a default model or Agent name.
pub(super) struct NativePermission {
    pub(super) policy: Map<String, Value>,
    pub(super) mode_id: &'static str,
    label: String,
    description: String,
}

impl NativePermission {
    pub(super) fn from_resume(result: &Value) -> Result<Self, String> {
        let approval = result
            .get("approvalPolicy")
            .filter(|value| value.is_string() || value.is_object())
            .ok_or("Codex resume did not report its approval policy")?;
        let reviewer = result
            .get("approvalsReviewer")
            .filter(|value| value.is_string())
            .ok_or("Codex resume did not report its approval reviewer")?;
        let sandbox = result
            .get("sandbox")
            .filter(|value| value.get("type").is_some_and(Value::is_string))
            .ok_or("Codex resume did not report its sandbox policy")?;
        let label = match sandbox["type"].as_str() {
            Some("readOnly") => "Read only (CLI)",
            Some("dangerFullAccess") => "Full filesystem access (CLI)",
            Some("workspaceWrite") => "Workspace access (CLI)",
            _ => "CLI permissions",
        };
        Ok(Self {
            mode_id: if crate::full_access::codex_cli_is_full_access(
                sandbox["type"].as_str(),
                approval.as_str(),
            ) {
                "cli-full-access"
            } else if matches!(
                sandbox["type"].as_str(),
                Some("readOnly" | "dangerFullAccess")
            ) {
                "cli-policy"
            } else if approval.as_str() == Some("never") {
                "cli-always-approve"
            } else {
                "cli-policy"
            },
            policy: Map::from_iter([
                ("approvalPolicy".into(), approval.clone()),
                ("approvalsReviewer".into(), reviewer.clone()),
                ("sandboxPolicy".into(), sandbox.clone()),
            ]),
            label: label.into(),
            description: format!(
                "Native approval policy: {approval}; reviewer: {reviewer}. The CLI's existing filesystem and network rules are preserved."
            ),
        })
    }

    pub(super) fn decorate(&self, options: &mut [SessionConfigOption]) {
        if let Some(option) = options
            .iter_mut()
            .find(|option| option.id == "permission_mode")
        {
            option.choices.push(SessionConfigChoice {
                value: self.mode_id.into(),
                name: self.label.clone(),
                description: Some(self.description.clone()),
            });
        }
    }
}

pub(crate) fn history_tool_event(item: &Value, completed: bool) -> Option<SessionEventKind> {
    // A future terminal status is not proof of completion. Preserve it through
    // generic history rendering rather than using the live event's terminal default.
    if completed
        && item
            .get("status")
            .and_then(Value::as_str)
            .is_some_and(|status| {
                !["completed", "failed", "declined", "cancelled"].contains(&status)
            })
    {
        return None;
    }
    super::codex_tool_event(item, completed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn resume_preserves_native_roots_network_and_approval_ownership() {
        let sandbox = json!({"type":"workspaceWrite","writableRoots":["/original-extra"],"networkAccess":true,"excludeTmpdirEnvVar":true,"excludeSlashTmp":true});
        let result =
            json!({"approvalPolicy":"untrusted","approvalsReviewer":"user","sandbox":sandbox});
        let native = NativePermission::from_resume(&result).unwrap();
        assert_eq!(native.policy["sandboxPolicy"], sandbox);
        assert_eq!(native.policy["approvalPolicy"], "untrusted");
        assert_eq!(native.policy["approvalsReviewer"], "user");
        assert!(NativePermission::from_resume(&json!({"sandbox":sandbox})).is_err());
    }

    #[test]
    fn expanded_native_policy_is_identified_when_selected_again() {
        for (sandbox, approval, expected) in [
            ("dangerFullAccess", json!("never"), "cli-full-access"),
            ("dangerFullAccess", json!("untrusted"), "cli-policy"),
            ("dangerFullAccess", json!("on-request"), "cli-policy"),
            ("dangerFullAccess", json!("on-failure"), "cli-policy"),
            (
                "dangerFullAccess",
                json!({"reject": {"sandbox_approval": true}}),
                "cli-policy",
            ),
            ("workspaceWrite", json!("never"), "cli-always-approve"),
            ("workspaceWrite", json!("untrusted"), "cli-policy"),
            ("readOnly", json!("never"), "cli-policy"),
        ] {
            let native = NativePermission::from_resume(&json!({
                "approvalPolicy": approval,
                "approvalsReviewer": "user",
                "sandbox": {"type": sandbox},
            }))
            .unwrap();
            assert_eq!(native.mode_id, expected, "{sandbox} / {approval}");
        }
    }

    /// Full access, for Synchord's own tools, is an Agent that approves every
    /// call outside any sandbox (`full_access.rs`). A CLI thread whose sandbox
    /// is off while its approval policy still sends commands to the person
    /// (`untrusted`) is only the second half of that, so the tools ask there;
    /// with `never` it is both.
    #[test]
    fn a_cli_thread_without_a_sandbox_that_still_asks_is_not_in_full_access() {
        let in_full_access = |approval: &str| {
            let native = NativePermission::from_resume(&json!({
                "approvalPolicy": approval,
                "approvalsReviewer": "user",
                "sandbox": {"type": "dangerFullAccess"},
            }))
            .unwrap();
            crate::full_access::in_full_access(
                synchord_protocol::AgentKind::Codex,
                &crate::session::snapshot_saved_in(native.mode_id).config_options,
            )
        };
        assert!(in_full_access("never"));
        assert!(
            !in_full_access("untrusted"),
            "a CLI thread that asks the person before commands is treated as full access"
        );
    }
}
