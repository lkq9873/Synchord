//! Antigravity's local desktop server. Vendor JSON stays in this adapter;
//! only Synchord's account, model and conversation types leave it.
mod account;
mod agents;
mod anchors;
mod artifacts;
pub(crate) mod browser;
mod connect;
pub(crate) mod extensions;
pub(crate) mod install;
mod launch_options;
mod login;
pub(crate) mod marketplace;
mod model_menu;
mod orchestrator;
pub(crate) mod permissions;
mod policy;
mod process;
pub(crate) mod progress;
mod projection;
mod quota_summary;
mod session;
pub(crate) mod settings;
mod turn_diffs;

pub(crate) use account::{descriptor, health};
pub(crate) use agents::start_options;
pub(crate) use anchors::{DIRECTORY as STATE_DIRECTORY, prune_except};
pub(crate) use login::{PreparedLogin, prepare_login, terminal_helper};
pub(crate) use policy::{choices as permission_choices, uri_path};
pub(crate) use process::{Runtime, shared, shutdown};
#[allow(unused_imports)]
pub(crate) use session::{
    ServerSession, artifact_review, commands_without_conversation, context, delete_side_history,
    forget, mentions,
};

/// Rebind only this conversation's private project; idempotent after a crash.
pub(crate) async fn relocate(
    id: &str,
    from: &synchord_protocol::AgentPath,
    to: &synchord_protocol::AgentPath,
    directories: &[String],
) -> Result<(), String> {
    policy::relocate(&shared().client().await?, id, from, to, directories, true).await
}

pub(crate) async fn check_relocation(
    id: &str,
    from: &synchord_protocol::AgentPath,
    to: &synchord_protocol::AgentPath,
    dirs: &[String],
) -> Result<(), String> {
    policy::relocate(&shared().client().await?, id, from, to, dirs, false).await
}
