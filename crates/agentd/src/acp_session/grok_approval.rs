//! Grok Build's approval policies (1.0.89).
//!
//! The fresh default is still full access. Asking, the workspace sandbox,
//! and the three tighter profiles are launch choices: `--sandbox PROFILE`
//! is a top-level `grok` flag, before `agent`, and `GROK_SANDBOX` outranks
//! the person's `config.toml`. Auto-review is `_meta.autoMode` on
//! `session/new` and `session/load`. It is per session, so it shares the
//! asking process. `session/set_mode` has no id for it, and `/auto-review`
//! is a billed model turn, so the mode is fixed when the conversation
//! starts. `--always-approve` and `/always-approve on` supersede `autoMode`.
//!
//! `devbox` starts, and was not one of the profiles to offer.

use synchord_protocol::{
    SessionConfigChangeBehavior, SessionConfigChoice, SessionConfigOption, SessionConfigValue,
};

pub(crate) const GROK_ASKING_PERMISSION_MODE: &str = "default";
pub(crate) const GROK_AUTO_APPROVE_PERMISSION_MODE: &str = "always-approve";
pub(crate) const GROK_SANDBOXED_AUTO_APPROVE_PERMISSION_MODE: &str = "always-approve-sandboxed";
pub(crate) const GROK_AUTO_REVIEW_PERMISSION_MODE: &str = "auto-review";
pub(crate) const GROK_READ_ONLY_PERMISSION_MODE: &str = "read-only";
pub(crate) const GROK_STRICT_PERMISSION_MODE: &str = "strict";
pub(crate) const GROK_MINIMAL_PERMISSION_MODE: &str = "minimal";

pub(crate) const GROK_ASKING_SETUP_PROMPT: &str = "/always-approve off";
pub(crate) const GROK_AUTO_SETUP_PROMPT: &str = "/always-approve on";
pub(crate) const GROK_APPROVAL_ASK: &str = "ask";
pub(crate) const GROK_APPROVAL_AUTO: &str = "auto";

pub(crate) const AUTO_REVIEW_FIXED: &str = "Grok auto-review is fixed when the conversation starts. Start a new conversation to change it.";

const AUTO_REVIEW_SENTENCE: &str = "Lets a classifier approve a routine tool call and asks the person before a call it will not allow, including a write to Grok's own config.";
const READ_ONLY_SENTENCE: &str = "Blocks writes outside ~/.grok and temporary directories, and blocks child-process network on Linux, while reads stay allowed.";
const STRICT_SENTENCE: &str = "Blocks reads outside the workspace, system paths and ~/.grok, blocks writes outside the workspace, ~/.grok/sessions and temporary directories, and blocks child-process network on Linux.";
const MINIMAL_SENTENCE: &str = "Blocks writes to the workspace and to temporary directories, blocks reads outside the workspace, ~/.grok and the paths Grok needs to start, and blocks child-process network on Linux.";

/// Fresh default first: an omitted choice starts as the first mode.
pub(crate) const GROK_PERMISSION_MODES: &[(&str, &str, &str)] = &[
    (
        GROK_AUTO_APPROVE_PERMISSION_MODE,
        "Full access",
        "Approves every tool call and runs without Grok's sandbox",
    ),
    (
        GROK_SANDBOXED_AUTO_APPROVE_PERMISSION_MODE,
        "Always approve in sandbox",
        "Approves every tool call inside Grok's workspace sandbox: writes stay in the workspace, ~/.grok and temp; network stays allowed",
    ),
    (
        GROK_ASKING_PERMISSION_MODE,
        "Ask before edits",
        "Asks before file edits, following Grok's observed ACP file-edit policy. Command execution may still run without asking.",
    ),
    (
        GROK_AUTO_REVIEW_PERMISSION_MODE,
        "Auto-review",
        AUTO_REVIEW_SENTENCE,
    ),
    (
        GROK_READ_ONLY_PERMISSION_MODE,
        "Read only",
        READ_ONLY_SENTENCE,
    ),
    (
        GROK_STRICT_PERMISSION_MODE,
        "Strict sandbox",
        STRICT_SENTENCE,
    ),
    (
        GROK_MINIMAL_PERMISSION_MODE,
        "Minimal sandbox",
        MINIMAL_SENTENCE,
    ),
];

pub(crate) fn grok_permission_choices() -> Vec<SessionConfigChoice> {
    GROK_PERMISSION_MODES
        .iter()
        .map(|(value, name, description)| SessionConfigChoice {
            value: (*value).to_owned(),
            name: (*name).to_owned(),
            description: Some((*description).to_owned()),
        })
        .collect()
}

/// `--always-approve` only for the two modes that approve every call.
/// Auto-review must not take it: the flag supersedes `autoMode`.
pub(crate) fn grok_permission_flag(mode: Option<&str>) -> Option<&'static str> {
    matches!(
        mode,
        Some(GROK_AUTO_APPROVE_PERMISSION_MODE | GROK_SANDBOXED_AUTO_APPROVE_PERMISSION_MODE)
    )
    .then_some("--always-approve")
}

/// The sandbox profile for this process. Asking and auto-review keep
/// whatever the person configured. The three named profiles, full access
/// (`off`) and the workspace profile are fixed for the process.
pub(crate) fn grok_sandbox_profile(mode: Option<&str>) -> Option<&'static str> {
    match mode {
        Some(GROK_AUTO_APPROVE_PERMISSION_MODE) => Some("off"),
        Some(GROK_SANDBOXED_AUTO_APPROVE_PERMISSION_MODE) => Some("workspace"),
        Some(GROK_READ_ONLY_PERMISSION_MODE) => Some(GROK_READ_ONLY_PERMISSION_MODE),
        Some(GROK_STRICT_PERMISSION_MODE) => Some(GROK_STRICT_PERMISSION_MODE),
        Some(GROK_MINIMAL_PERMISSION_MODE) => Some(GROK_MINIMAL_PERMISSION_MODE),
        _ => None,
    }
}

/// `session/new` and `session/load` `_meta.autoMode`. Per session, not a
/// process key.
pub(crate) fn session_auto_mode(mode: Option<&str>) -> bool {
    mode == Some(GROK_AUTO_REVIEW_PERMISSION_MODE)
}

pub(crate) fn resolve_grok_permission_mode(
    requested: Option<&str>,
    restored: Option<&str>,
) -> Result<&'static str, String> {
    match requested.or(restored) {
        None => Ok(GROK_AUTO_APPROVE_PERMISSION_MODE),
        Some(mode) => GROK_PERMISSION_MODES
            .iter()
            .find(|(value, ..)| *value == mode)
            .map(|(value, ..)| *value)
            .ok_or_else(|| format!("unknown saved Grok permission mode: {mode}")),
    }
}

pub(crate) fn grok_permission_option(mode: &str) -> SessionConfigOption {
    SessionConfigOption {
        id: "permission_mode".to_owned(),
        name: "Permission mode".to_owned(),
        description: Some(
            "Chosen when the Grok session starts. Full access runs without Grok's sandbox. Always approve in sandbox uses the workspace profile. Asking is applied before the first user turn. Auto-review, read-only, strict and minimal are fixed for the process or the session and are not a live switch."
                .to_owned(),
        ),
        category: Some("mode".to_owned()),
        current_value: SessionConfigValue::String(mode.to_owned()),
        choices: grok_permission_choices(),
        change_behavior: SessionConfigChangeBehavior::NewSession,
    }
}

/// Ask or auto on the sandbox this conversation already started with.
/// Auto-review is the only choice while that session is in auto-review:
/// `session/set_mode` cannot select it, and leaving it was not measured.
pub(crate) fn grok_approval_option(value: &str) -> SessionConfigOption {
    let auto_review = value == GROK_AUTO_REVIEW_PERMISSION_MODE;
    SessionConfigOption {
        id: "approval".to_owned(),
        name: "Approval".to_owned(),
        description: Some(if auto_review {
            "Fixed when this conversation started. A classifier approves a routine tool call and the person is asked before a call it will not allow. This is not a live switch."
                .to_owned()
        } else {
            "Ask before file edits, or approve tool calls, for this conversation. Grok's /always-approve. The sandbox stays the one this conversation started with."
                .to_owned()
        }),
        category: None,
        current_value: SessionConfigValue::String(value.to_owned()),
        choices: approval_choices(value),
        change_behavior: SessionConfigChangeBehavior::Live,
    }
}

fn approval_choices(value: &str) -> Vec<SessionConfigChoice> {
    if value == GROK_AUTO_REVIEW_PERMISSION_MODE {
        return vec![SessionConfigChoice {
            value: GROK_AUTO_REVIEW_PERMISSION_MODE.to_owned(),
            name: "Auto-review".to_owned(),
            description: Some(AUTO_REVIEW_SENTENCE.to_owned()),
        }];
    }
    vec![
        SessionConfigChoice {
            value: GROK_APPROVAL_ASK.to_owned(),
            name: "Ask".to_owned(),
            description: Some("Ask before file edits".to_owned()),
        },
        SessionConfigChoice {
            value: GROK_APPROVAL_AUTO.to_owned(),
            name: "Auto-approve".to_owned(),
            description: Some("Approve tool calls in this conversation".to_owned()),
        },
    ]
}

pub(crate) fn approval_for_launch(mode: &str) -> &'static str {
    match mode {
        GROK_AUTO_APPROVE_PERMISSION_MODE | GROK_SANDBOXED_AUTO_APPROVE_PERMISSION_MODE => {
            GROK_APPROVAL_AUTO
        }
        GROK_AUTO_REVIEW_PERMISSION_MODE => GROK_AUTO_REVIEW_PERMISSION_MODE,
        _ => GROK_APPROVAL_ASK,
    }
}

/// The slash that makes this conversation match `approval`, or nothing when
/// the launch already did, or when auto-review must not be overridden.
/// A missing launch mode still counts as approving, as it did before the
/// sandbox profiles. Read-only, strict and minimal start in ask and send
/// `/always-approve off`, so a configured always-approve is not inherited.
pub(crate) fn grok_approval_prompt(
    launch_mode: Option<&str>,
    approval: Option<&str>,
) -> Option<&'static str> {
    if session_auto_mode(launch_mode) || approval == Some(GROK_AUTO_REVIEW_PERMISSION_MODE) {
        return None;
    }
    let want_auto = approval != Some(GROK_APPROVAL_ASK);
    let launch_auto = matches!(
        launch_mode,
        None | Some(
            GROK_AUTO_APPROVE_PERMISSION_MODE | GROK_SANDBOXED_AUTO_APPROVE_PERMISSION_MODE
        )
    );
    match (launch_auto, want_auto) {
        (false, false) | (true, false) => Some(GROK_ASKING_SETUP_PROMPT),
        (false, true) => Some(GROK_AUTO_SETUP_PROMPT),
        (true, true) => None,
    }
}

/// Auto-review cannot be entered or left on a live conversation.
pub(crate) fn approval_change_refused(current: &str, requested: &str) -> bool {
    current != requested
        && (current == GROK_AUTO_REVIEW_PERMISSION_MODE
            || requested == GROK_AUTO_REVIEW_PERMISSION_MODE)
}

/// A saved ask or auto is restored, except on an auto-review session, which
/// stays auto-review and sends no slash.
pub(crate) fn saved_approval_to_restore(launch_mode: Option<&str>, saved: &str) -> bool {
    !session_auto_mode(launch_mode) && (saved == GROK_APPROVAL_ASK || saved == GROK_APPROVAL_AUTO)
}
