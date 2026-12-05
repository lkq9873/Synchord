//! Whether a conversation runs in full access: its Agent approves every call
//! and runs outside any sandbox, its own most open mode.
//!
//! Synchord's own desktop tools, the browser and the Windows tool, then do not
//! ask either (Grok Build in full access still stopped
//! on a browser question). An Agent that may already run any command on the
//! machine is not held back by a question about a page; the question only
//! stopped its work. A mode that approves everything inside a sandbox is not
//! full access: the desktop tools act outside the sandbox, so they still ask.
//! The host's own refusals hold in every mode (password fields, sign-in
//! prompts, Synchord's windows, the tool's switch, downloads).

use synchord_protocol::{AgentKind, SessionConfigOption, SessionConfigValue};

/// Each Agent's own permission values for full access, as its adapter names
/// them in `permission_mode`. Held to the desktop's list of modes that open
/// the approval boundary (`dangerousConfig.ts`) by a test below.
pub(crate) fn modes(agent: AgentKind) -> &'static [&'static str] {
    match agent {
        AgentKind::Claude => &["bypassPermissions"],
        // Synchord's own, and a CLI thread's with Codex's sandbox off and
        // approval policy `never` (`codex_cli_is_full_access`);
        // `cli-always-approve` keeps the workspace sandbox.
        AgentKind::Codex => &["agent-full-access", "cli-full-access"],
        // Without Grok's sandbox; `always-approve-sandboxed` keeps it.
        // Live `approval` must also stay approving (`in_full_access`).
        AgentKind::Grok => &["always-approve"],
        // `allowAll` in a host started without its sandbox (`muse --yolo`);
        // `allowAll` in a sandboxed host is shown as itself. A tightened
        // permission profile beside it asks again (`in_full_access`).
        AgentKind::Muse => &["full-access"],
        // Outside the desktop server's terminal sandbox; its `always-approve`
        // runs inside it.
        AgentKind::Antigravity => &["full-access"],
    }
}

/// Whether a resumed Codex CLI thread's reported sandbox and approval policy
/// together constitute full access (outside any sandbox and never asking).
pub(crate) fn codex_cli_is_full_access(
    sandbox_type: Option<&str>,
    approval_policy: Option<&str>,
) -> bool {
    sandbox_type == Some("dangerFullAccess") && approval_policy == Some("never")
}

/// Whether the conversation's permission options, as they stand now, place it
/// in full access: both outside its Agent's sandbox and approving every call.
pub(crate) fn in_full_access(agent: AgentKind, options: &[SessionConfigOption]) -> bool {
    let option_value = |id: &str| {
        options
            .iter()
            .find(|option| option.id == id)
            .map(|option| &option.current_value)
    };
    let mode_open = matches!(
        option_value("permission_mode"),
        Some(SessionConfigValue::String(value)) if modes(agent).contains(&value.as_str())
    );
    if !mode_open {
        return false;
    }
    match agent {
        // Grok Build's live `approval` option switches `/always-approve` off
        // while keeping `permission_mode` at the launch value. Older snapshots
        // without an `approval` option follow `permission_mode`.
        AgentKind::Grok => match option_value("approval") {
            None => true,
            Some(SessionConfigValue::String(value)) => {
                value == crate::acp_session::GROK_APPROVAL_AUTO
            }
            Some(_) => false,
        },
        // Muse Code's permission profile is a second, live control beside
        // the approval mode: it rewrites the filesystem, network, approval
        // and reviewer axes together and leaves the approval mode itself
        // untouched (measured on 1.4.24: `:read-only` in a full-access host
        // commits axes `approval: onRequest, filesystem: sandboxed` and
        // sends no `session/approvalModeChanged`, while `session/read`
        // still reports `allowAll`). Only no profile -- a full-access host
        // names none until one is picked -- or `:unrestricted` (axes
        // `approval: allowAll`, no sandbox) approves every call outside a
        // sandbox; any tightened profile asks again, as Muse itself does.
        // Older snapshots without a `permission_profile` option follow
        // `permission_mode`.
        AgentKind::Muse => match option_value("permission_profile") {
            None => true,
            Some(SessionConfigValue::String(value)) => value.is_empty() || value == ":unrestricted",
            Some(_) => false,
        },
        // Codex's resumed CLI threads encode both sandbox and approval into
        // `permission_mode` via `codex_cli_is_full_access`.
        AgentKind::Claude | AgentKind::Codex | AgentKind::Antigravity => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(mode: &str) -> Vec<SessionConfigOption> {
        crate::session::snapshot_saved_in(mode).config_options
    }

    #[test]
    fn only_the_unsandboxed_approve_everything_modes_are_full_access() {
        for (agent, open, kept) in [
            (AgentKind::Claude, "bypassPermissions", "acceptEdits"),
            (AgentKind::Codex, "agent-full-access", "cli-always-approve"),
            (
                AgentKind::Grok,
                "always-approve",
                "always-approve-sandboxed",
            ),
            (AgentKind::Muse, "full-access", "allowAll"),
            (AgentKind::Antigravity, "full-access", "always-approve"),
        ] {
            assert!(in_full_access(agent, &options(open)), "{agent:?} {open}");
            assert!(!in_full_access(agent, &options(kept)), "{agent:?} {kept}");
        }
        // One Agent's value is not another's: Grok's full access is not
        // Antigravity's sandboxed one.
        assert!(!in_full_access(
            AgentKind::Antigravity,
            &options("always-approve")
        ));
        assert!(!in_full_access(AgentKind::Claude, &[]));
    }

    #[test]
    fn grok_live_approval_and_codex_cli_approval_are_counted_with_sandbox() {
        use crate::acp_session::{
            GROK_APPROVAL_ASK, GROK_APPROVAL_AUTO, grok_approval_option, grok_permission_option,
        };
        let grok = |mode: &str, approval: &str| {
            vec![grok_permission_option(mode), grok_approval_option(approval)]
        };
        // Legacy Grok snapshot without an `approval` option still follows `permission_mode`.
        assert!(in_full_access(
            AgentKind::Grok,
            &[grok_permission_option("always-approve")]
        ));
        assert!(in_full_access(
            AgentKind::Grok,
            &grok("always-approve", GROK_APPROVAL_AUTO)
        ));
        assert!(!in_full_access(
            AgentKind::Grok,
            &grok("always-approve", GROK_APPROVAL_ASK)
        ));
        assert!(!in_full_access(
            AgentKind::Grok,
            &grok("always-approve", "auto-review")
        ));
        assert!(!in_full_access(
            AgentKind::Grok,
            &grok("always-approve-sandboxed", GROK_APPROVAL_AUTO)
        ));
        assert!(!in_full_access(
            AgentKind::Grok,
            &grok("default", GROK_APPROVAL_AUTO)
        ));
        let mut non_string_approval = grok_approval_option(GROK_APPROVAL_AUTO);
        non_string_approval.current_value = SessionConfigValue::Boolean(true);
        assert!(!in_full_access(
            AgentKind::Grok,
            &[
                grok_permission_option("always-approve"),
                non_string_approval
            ]
        ));

        // Muse Code in full access with a tightened permission profile
        // beside it asks again: the profile leaves `permission_mode` at
        // `full-access` (approval `allowAll`) while its own axes ask.
        let muse = |profile: Option<&str>| {
            let mut options = options("full-access");
            if let Some(profile) = profile {
                options.push(SessionConfigOption {
                    id: "permission_profile".to_owned(),
                    name: "Permission profile".to_owned(),
                    description: None,
                    category: Some("mode".to_owned()),
                    current_value: SessionConfigValue::String(profile.to_owned()),
                    choices: Vec::new(),
                    change_behavior: synchord_protocol::SessionConfigChangeBehavior::Live,
                });
            }
            options
        };
        assert!(in_full_access(AgentKind::Muse, &muse(None)));
        assert!(in_full_access(AgentKind::Muse, &muse(Some(""))));
        assert!(in_full_access(
            AgentKind::Muse,
            &muse(Some(":unrestricted"))
        ));
        for tightened in [":read-only", ":ask-me", ":auto-review"] {
            assert!(
                !in_full_access(AgentKind::Muse, &muse(Some(tightened))),
                "{tightened}"
            );
        }
        let mut non_string_profile = options("full-access");
        non_string_profile.push(SessionConfigOption {
            id: "permission_profile".to_owned(),
            name: "Permission profile".to_owned(),
            description: None,
            category: Some("mode".to_owned()),
            current_value: SessionConfigValue::Boolean(true),
            choices: Vec::new(),
            change_behavior: synchord_protocol::SessionConfigChangeBehavior::Live,
        });
        assert!(!in_full_access(AgentKind::Muse, &non_string_profile));
        // A tightened profile never opens a sandboxed conversation either.
        let mut sandboxed = muse(Some(":unrestricted"));
        sandboxed[0].current_value = SessionConfigValue::String("allowAll".to_owned());
        assert!(!in_full_access(AgentKind::Muse, &sandboxed));

        assert!(codex_cli_is_full_access(
            Some("dangerFullAccess"),
            Some("never")
        ));
        assert!(!codex_cli_is_full_access(
            Some("dangerFullAccess"),
            Some("untrusted")
        ));
        assert!(!codex_cli_is_full_access(
            Some("dangerFullAccess"),
            Some("on-request")
        ));
        assert!(!codex_cli_is_full_access(Some("dangerFullAccess"), None));
        assert!(!codex_cli_is_full_access(
            Some("workspaceWrite"),
            Some("never")
        ));
    }

    /// Every full access value is one the desktop already marks as opening
    /// the approval boundary (red, confirmed when chosen), so the two lists
    /// cannot drift apart. Not on Windows: its suite builds a copy of
    /// `crates/` alone, without the desktop's sources, and the list is the
    /// same on every platform.
    #[cfg(not(windows))]
    #[test]
    fn every_full_access_mode_is_one_the_desktop_marks_as_open() {
        const AGENTS: [AgentKind; 5] = [
            AgentKind::Claude,
            AgentKind::Codex,
            AgentKind::Grok,
            AgentKind::Muse,
            AgentKind::Antigravity,
        ];
        let desktop = include_str!("../../../apps/desktop/src/dangerousConfig.ts");
        for agent in AGENTS {
            let key = format!(
                "  {}: [",
                serde_json::to_value(agent).unwrap().as_str().unwrap()
            );
            let line = desktop
                .lines()
                .find(|line| line.starts_with(&key))
                .unwrap_or_else(|| panic!("{key} is listed in dangerousConfig.ts"));
            for mode in modes(agent) {
                assert!(
                    line.contains(&format!("\"{mode}\"")),
                    "{agent:?} {mode}: {line}"
                );
            }
        }
    }
}
