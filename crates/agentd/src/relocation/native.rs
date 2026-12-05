//! Only owned native metadata is touched. Never copy accounts, config or credentials.
use super::snapshot::Result;
use crate::persistence::StoredSessionIdentity;
use std::path::Path;
use synchord_protocol::{AgentKind, AgentPath};

pub(super) async fn bind(
    stored: &StoredSessionIdentity,
    from: &AgentPath,
    to: &AgentPath,
    root: &Path,
) -> Result<()> {
    match stored.agent {
        AgentKind::Grok => crate::acp_session::relocate_native(
            &stored.native_session_id,
            from.as_str(),
            to.as_str(),
            true,
        ),
        AgentKind::Antigravity => {
            let dirs = crate::session_directories::read(root, &stored.session_id);
            crate::antigravity_server::relocate(&stored.native_session_id, from, to, &dirs).await
        }
        // These adapters bind at strict resume / the next native turn. No replacement or prompt.
        AgentKind::Codex | AgentKind::Muse | AgentKind::Claude => Ok(()),
    }
}
pub(super) async fn preflight(
    stored: &StoredSessionIdentity,
    to: &AgentPath,
    root: &Path,
) -> Result<()> {
    match stored.agent {
        AgentKind::Grok => crate::acp_session::relocate_native(
            &stored.native_session_id,
            stored.workspace_path.as_str(),
            to.as_str(),
            false,
        ),
        AgentKind::Antigravity => {
            crate::antigravity_server::check_relocation(
                &stored.native_session_id,
                &stored.workspace_path,
                to,
                &crate::session_directories::read(root, &stored.session_id),
            )
            .await
        }
        _ => Ok(()),
    }
}
