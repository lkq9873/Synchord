//! Grok Build's `config.toml`, its instruction files, its coding data choice
//! and its import of Claude Code's setup, with no conversation.
//!
//! The settings and the import are files, read and written as the
//! conversation's dialogs do. The coding data choice is an xAI account
//! setting Grok reads and writes over its agent protocol without a session
//! (`_x.ai/auth/info`, `_x.ai/privacy/setCodingDataRetention`); it is asked of
//! a `grok agent stdio` of its own, as Usage and accounts reads the account,
//! and no session is made. Grok lists its memory notes only for a session
//! (`_x.ai/memory/list` refused a call without `sessionId` on 1.0.89, isolated
//! home), so they are left to a conversation.
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use synchord_protocol::{
    AgentGrokSettingsParams, AgentKind, AgentPrivacyParams, AutoMemoryState, GrokImportPreview,
    GrokImportRun, GrokSettingScope, GrokSettings, GrokSettingsWrite, MemoryFile,
    RunAgentGrokImportParams, SessionPrivacy, SetAgentGrokSettingParams, SetAgentPrivacyParams,
    connect_rpc,
};
use tokio::process::Command;

use super::{Error, folder, only};
use crate::acp_session::{grok_import, grok_memory, grok_privacy, grok_settings};
use crate::process_tree::ProcessTree;

/// As long as a conversation's privacy call is given.
const PRIVACY_WAIT: Duration = Duration::from_secs(20);
const MAX_CONFIG_BYTES: u64 = 1024 * 1024;

pub(super) const NOTES_IN_A_CONVERSATION: &str = "Grok Build lists its memory notes only for one of its conversations; open one to see or remove them.";

fn workspace(path: Option<&synchord_protocol::AgentPath>) -> Result<Option<PathBuf>, Error> {
    path.map(|path| folder(path).map(Path::to_path_buf))
        .transpose()
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, Error> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| (-32603, error.to_string()))?
        .map_err(|reason| (-32000, reason))
}

pub(super) async fn read_settings(params: AgentGrokSettingsParams) -> Result<GrokSettings, Error> {
    let workspace = workspace(params.workspace_path.as_ref())?;
    blocking(move || grok_settings::read_settings(workspace.as_deref())).await
}

pub(super) async fn set_setting(
    params: SetAgentGrokSettingParams,
) -> Result<GrokSettingsWrite, Error> {
    let workspace = workspace(params.workspace_path.as_ref())?;
    if workspace.is_none() && params.scope == GrokSettingScope::Project {
        return Err((
            -32602,
            "Choose a project to change its own Grok Build settings.".to_owned(),
        ));
    }
    let (key, scope, value) = (params.key, params.scope, params.value);
    let written = {
        let key = key.clone();
        blocking(move || grok_settings::apply(workspace.as_deref(), &key, scope, value.as_ref()))
            .await?
    };
    Ok(GrokSettingsWrite {
        settings: written.settings,
        key,
        scope,
        previous_effective: written.previous_effective,
        effective: written.effective,
        read_back: written.read_back,
    })
}

/// The instruction files Grok reads in the folder, and its memory as the
/// person's settings leave it for new conversations.
pub(super) fn memory_files(workspace: &Path) -> (Vec<MemoryFile>, AutoMemoryState) {
    let files = grok_memory::instruction_files(workspace, grok_memory::grok_home().as_deref());
    let enabled = grok_settings::user_config_path()
        .ok()
        .and_then(|path| {
            crate::acp_session::grok_toml::read_config_file(&path, MAX_CONFIG_BYTES).ok()
        })
        .flatten()
        .and_then(|text| crate::acp_session::grok_toml::parse_table(&text).ok())
        .and_then(|table| {
            crate::acp_session::grok_toml::get_path(&table, &["memory", "enabled"])
                .and_then(toml::Value::as_bool)
        })
        .unwrap_or(false);
    let status = if enabled {
        "on in Grok Build's settings for new conversations"
    } else {
        "experimental and off; [memory] enabled = true in ~/.grok/config.toml turns it on for new conversations"
    };
    (
        files,
        AutoMemoryState {
            enabled,
            // A conversation's own switch is its alone.
            toggleable: false,
            status: status.to_owned(),
        },
    )
}

/// A `grok agent stdio` of the page's own, initialized and never given a
/// session.
struct Account {
    rpc: synchord_protocol::RpcClient,
    child: ProcessTree,
    /// What `initialize` answered: the commands Grok names before a session
    /// among the rest.
    initialized: Value,
}

impl Account {
    async fn start() -> Result<Self, Error> {
        let program = crate::agent_registry::resolve_executable(
            &crate::agent_registry::launch_for(AgentKind::Grok).command,
        )
        .ok_or_else(|| {
            (
                -32000,
                "Grok Build is not installed where this service runs.".to_owned(),
            )
        })?;
        let mut child = ProcessTree::spawn(
            Command::new(program)
                .args(["agent", "stdio"])
                .envs([crate::grok_update::no_self_update()])
                .env("NO_COLOR", "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null()),
        )
        .map_err(|error| (-32000, format!("Grok Build could not be started: {error}")))?;
        let (Some(stdin), Some(stdout)) = (child.stdin(), child.stdout()) else {
            return Err((-32000, "Grok Build could not be started.".to_owned()));
        };
        let (rpc, mut inbox) = connect_rpc(stdout, stdin);
        tokio::spawn(async move { while inbox.recv().await.is_some() {} });
        let mut account = Self {
            rpc,
            child,
            initialized: Value::Null,
        };
        account.initialized = account
            .call(
                "initialize",
                json!({
                    "protocolVersion": 1,
                    "clientCapabilities": {
                        "fs": {"readTextFile": false, "writeTextFile": false},
                        "terminal": false
                    },
                    "clientInfo": {"name": "Synchord", "version": env!("CARGO_PKG_VERSION")}
                }),
            )
            .await
            .map_err(|(code, reason)| {
                (
                    code,
                    format!("Grok Build did not start its agent: {reason}"),
                )
            })?;
        Ok(account)
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, Error> {
        tokio::time::timeout(PRIVACY_WAIT, self.rpc.call(method, params))
            .await
            .map_err(|_| (-32000, "Grok Build did not answer in time.".to_owned()))?
            .map_err(|error| (-32000, error.to_string()))
    }

    /// Its input closed, so it exits; stopped if it has not soon.
    async fn finish(mut self) {
        self.rpc.close().await;
        if tokio::time::timeout(Duration::from_secs(2), self.child.wait())
            .await
            .is_err()
        {
            self.child.start_kill();
        }
    }

    async fn privacy(&self) -> Result<SessionPrivacy, Error> {
        let info = self
            .call("_x.ai/auth/info", json!({}))
            .await
            .map_err(|(code, reason)| (code, format!("Grok Build could not say: {reason}")))?;
        Ok(grok_privacy::privacy_from_info(&info))
    }
}

/// What `initialize` of a `grok agent stdio` of the page's own answers, the
/// commands Grok names before a session among it (`agent.commands`).
pub(super) async fn initialized() -> Result<Value, Error> {
    let mut account = Account::start().await?;
    let initialized = std::mem::take(&mut account.initialized);
    account.finish().await;
    Ok(initialized)
}

pub(super) async fn privacy(params: AgentPrivacyParams) -> Result<SessionPrivacy, Error> {
    only(params.agent, AgentKind::Grok, "Coding data settings")?;
    let account = Account::start().await?;
    let privacy = account.privacy().await;
    account.finish().await;
    privacy
}

pub(super) async fn set_privacy(params: SetAgentPrivacyParams) -> Result<SessionPrivacy, Error> {
    only(params.agent, AgentKind::Grok, "Coding data settings")?;
    let account = Account::start().await?;
    let changed = async {
        if !account.privacy().await?.signed_in {
            return Err((
                -32602,
                "Sign in to Grok Build with an account to choose this.".to_owned(),
            ));
        }
        let answer = account
            .call(
                "_x.ai/privacy/setCodingDataRetention",
                json!({"codingDataRetentionOptOut": !params.coding_data_opted_in}),
            )
            .await
            .map_err(|(code, reason)| (code, format!("xAI did not change it: {reason}")))?;
        grok_privacy::privacy_from_change(&answer).map_err(|reason| (-32000, reason))
    }
    .await;
    account.finish().await;
    changed
}

pub(super) async fn import_preview() -> Result<GrokImportPreview, Error> {
    blocking(grok_import::preview).await
}

pub(super) async fn import_run(params: RunAgentGrokImportParams) -> Result<GrokImportRun, Error> {
    if !params.confirmed {
        return Err((-32000, grok_import::CONFIRM.to_owned()));
    }
    blocking(grok_import::run_import).await
}
