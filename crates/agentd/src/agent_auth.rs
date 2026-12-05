use std::ffi::OsString;
use std::path::PathBuf;

use synchord_protocol::{AgentAuthAction, AgentAuthActionId, AgentAuthState, AgentKind};

use crate::agent_registry::{launch_for, resolve_executable};
use crate::terminal::WorkspaceTerminal;

pub(crate) struct StartedAgentAuth {
    pub terminal: WorkspaceTerminal,
    pub title: String,
}

struct AuthLaunch {
    args: &'static [&'static str],
    title: &'static str,
}

pub(crate) fn actions_for(
    kind: AgentKind,
    available: bool,
    auth: AgentAuthState,
) -> Vec<AgentAuthAction> {
    if !available {
        return Vec::new();
    }
    match kind {
        AgentKind::Grok => with_signed_out_action(
            vec![
                sign_in(
                    "Sign in / switch account",
                    "Run Grok Build's device-code flow in a temporary terminal.",
                ),
                sign_out(
                    "Sign out",
                    "Ask Grok Build to clear its cached credentials.",
                ),
            ],
            auth,
        ),
        AgentKind::Muse => vec![
            sign_in("Sign in with Meta account", "Approve a device code in your browser to use your Muse Code account. An environment API key still takes precedence."),
            AgentAuthAction { id: AgentAuthActionId::InspectAccount, label: "Open official account status".into(), description: "Open the official client, then use /status to inspect BILLING and /usage for the allowance. Synchord does not parse or store this terminal.".into(), destructive: false },
        ],
        AgentKind::Codex => with_signed_out_action(
            vec![
                sign_in(
                    "Sign in / switch account",
                    "Run Codex's device authentication flow in a temporary terminal.",
                ),
                sign_out("Sign out", "Ask Codex to remove its stored authentication."),
            ],
            auth,
        ),
        AgentKind::Claude => with_signed_out_action(
            vec![
                sign_in(
                    "Sign in / switch account",
                    "Run Claude Code's native account login flow in a temporary terminal.",
                ),
                sign_out(
                    "Sign out",
                    "Ask Claude Code to remove its stored authentication.",
                ),
            ],
            auth,
        ),
        AgentKind::Antigravity => vec![sign_in(
            "Sign in to Antigravity",
            "Open the desktop server's own sign-in link in a temporary terminal.",
        )],
    }
}

/// A checked launch, not yet allowed to touch account state. Keep it under
/// agentd's session and terminal lifecycle locks until it is started.
pub(crate) enum PreparedAuth {
    Command {
        executable: PathBuf,
        directory: PathBuf,
        args: &'static [&'static str],
        title: &'static str,
    },
    Antigravity(crate::antigravity_server::PreparedLogin),
}

pub(crate) async fn prepare(
    kind: AgentKind,
    action: AgentAuthActionId,
    cols: u16,
    rows: u16,
    paste_code: bool,
) -> Result<PreparedAuth, String> {
    crate::terminal::validate_size(cols, rows).map_err(|error| error.to_string())?;
    if kind == AgentKind::Antigravity {
        if action != AgentAuthActionId::SignIn {
            return Err("authentication action is not supported for this Agent".into());
        }
        return crate::antigravity_server::prepare_login(paste_code)
            .await
            .map(PreparedAuth::Antigravity);
    }
    actions_for(kind, true, AgentAuthState::SignedIn)
        .into_iter()
        .find(|candidate| candidate.id == action)
        .ok_or_else(|| "authentication action is not supported for this Agent".to_owned())?;
    let specification = launch_spec(kind, action)
        .ok_or_else(|| "authentication action has no verified native command".to_owned())?;
    let launch = launch_for(kind);
    let executable = resolve_executable(&launch.command)
        .ok_or_else(|| format!("{} executable is unavailable", launch.name))?;
    if kind == AgentKind::Muse && !muse_browser_login_supported(&executable).await {
        return Err(
            "This Muse Code version has no verified browser account login; update it first".into(),
        );
    }
    Ok(PreparedAuth::Command {
        executable,
        directory: auth_working_directory()?,
        args: specification.args,
        title: specification.title,
    })
}

impl PreparedAuth {
    pub(crate) async fn start(self, cols: u16, rows: u16) -> Result<StartedAgentAuth, String> {
        let (executable, directory, args, title) = match self {
            Self::Command {
                executable,
                directory,
                args,
                title,
            } => (executable, directory, args, title),
            Self::Antigravity(login) => return login.start(cols, rows).await,
        };
        let terminal = WorkspaceTerminal::open_command(
            directory,
            executable.into_os_string(),
            args.iter().map(OsString::from).collect(),
            cols,
            rows,
        )
        .await
        .map_err(|error| error.to_string())?;
        Ok(StartedAgentAuth {
            terminal,
            title: title.to_owned(),
        })
    }
}

fn with_signed_out_action(
    mut actions: Vec<AgentAuthAction>,
    auth: AgentAuthState,
) -> Vec<AgentAuthAction> {
    if auth != AgentAuthState::SignedIn {
        actions.retain(|action| action.id != AgentAuthActionId::SignOut);
    }
    actions
}

fn sign_in(label: &str, description: &str) -> AgentAuthAction {
    AgentAuthAction {
        id: AgentAuthActionId::SignIn,
        label: label.to_owned(),
        description: description.to_owned(),
        destructive: false,
    }
}

fn sign_out(label: &str, description: &str) -> AgentAuthAction {
    AgentAuthAction {
        id: AgentAuthActionId::SignOut,
        label: label.to_owned(),
        description: description.to_owned(),
        destructive: true,
    }
}

fn launch_spec(kind: AgentKind, action: AgentAuthActionId) -> Option<AuthLaunch> {
    let (args, title): (&[&str], &str) = match (kind, action) {
        (AgentKind::Grok, AgentAuthActionId::SignIn) => {
            (&["login", "--device-auth"], "Grok Build sign in")
        }
        (AgentKind::Grok, AgentAuthActionId::SignOut) => (&["logout"], "Grok Build sign out"),
        (AgentKind::Codex, AgentAuthActionId::SignIn) => {
            (&["login", "--device-auth"], "Codex sign in")
        }
        (AgentKind::Codex, AgentAuthActionId::SignOut) => (&["logout"], "Codex sign out"),
        (AgentKind::Claude, AgentAuthActionId::SignIn) => (
            &["auth", "login", "--claudeai"],
            "Claude Code subscription sign in",
        ),
        (AgentKind::Claude, AgentAuthActionId::SignOut) => {
            (&["auth", "logout"], "Claude Code sign out")
        }
        (AgentKind::Muse, AgentAuthActionId::SignIn) => (&["login"], "Muse Code account sign in"),
        (AgentKind::Muse, AgentAuthActionId::InspectAccount) => (
            &["--no-session-log"],
            "Muse Code account status — /status, /usage",
        ),
        _ => return None,
    };
    Some(AuthLaunch { args, title })
}

fn auth_working_directory() -> Result<PathBuf, String> {
    if let Some(user_directory) = std::env::var_os("HOME").map(PathBuf::from)
        && user_directory.is_absolute()
        && user_directory.is_dir()
    {
        return Ok(user_directory);
    }
    std::env::current_dir()
        .map_err(|error| format!("cannot resolve auth working directory: {error}"))
}

/// Version-gate without opening an account flow or reading auth storage.
pub(crate) async fn muse_browser_login_supported(path: &std::path::Path) -> bool {
    use tokio::io::AsyncReadExt;
    let Ok(mut child) = crate::process_tree::spawn_child(
        tokio::process::Command::new(path)
            .args(["login", "--help"])
            .env("MUSE_NO_AUTO_UPDATE", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true),
    ) else {
        return false;
    };
    let Some(output) = child.stdout.take() else {
        let _ = child.kill().await;
        return false;
    };
    let mut bytes = Vec::new();
    let result = tokio::time::timeout(std::time::Duration::from_secs(8), async {
        output.take(8193).read_to_end(&mut bytes).await.ok()?;
        let status = child.wait().await.ok()?;
        Some(
            status.success()
                && bytes.len() <= 8192
                && String::from_utf8_lossy(&bytes).contains("approve a code in your browser"),
        )
    })
    .await;
    let _ = child.kill().await;
    matches!(result, Ok(Some(true)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_do_not_expose_commands_or_secret_values() {
        for kind in [
            AgentKind::Grok,
            AgentKind::Muse,
            AgentKind::Codex,
            AgentKind::Claude,
            AgentKind::Antigravity,
        ] {
            let serialized =
                serde_json::to_string(&actions_for(kind, true, AgentAuthState::SignedIn)).unwrap();
            assert!(!serialized.contains("--api-key-stdin"));
            assert!(!serialized.contains("device-auth"));
            assert!(!serialized.to_ascii_lowercase().contains("token="));
        }
    }

    #[test]
    fn only_verified_agent_action_pairs_have_launches() {
        // Antigravity signs in on its desktop server: its CLI is launched for nothing.
        for action in [
            AgentAuthActionId::SignIn,
            AgentAuthActionId::SignOut,
            AgentAuthActionId::InspectAccount,
        ] {
            assert!(launch_spec(AgentKind::Antigravity, action).is_none());
        }
    }

    #[test]
    fn unavailable_agents_offer_no_auth_actions() {
        assert!(actions_for(AgentKind::Claude, false, AgentAuthState::Unknown).is_empty());
    }

    #[test]
    fn sign_out_requires_verified_signed_in_state() {
        let unknown = actions_for(AgentKind::Claude, true, AgentAuthState::Unknown);
        assert!(
            unknown
                .iter()
                .all(|action| action.id != AgentAuthActionId::SignOut)
        );
        let signed_in = actions_for(AgentKind::Claude, true, AgentAuthState::SignedIn);
        assert!(
            signed_in
                .iter()
                .any(|action| action.id == AgentAuthActionId::SignOut)
        );
    }
}
