//! Native deletion is separate from deleting Synchord's saved journal.

use serde_json::{Value, json};
use synchord_protocol::{
    AgentKind, DeleteNativeSessionOutcome, DeleteNativeSessionParams, DeleteNativeSessionResponse,
    DeleteNativeSessionsParams, DeleteNativeSessionsResponse, MAX_NATIVE_HISTORY_DELETE_MANY,
    NativeHistoryRemovalKind, NativeSessionIdentity, SessionTransport,
};

use crate::ServerState;

pub(super) const ANTIGRAVITY_UNAVAILABLE: &str = "Deleting Antigravity CLI or desktop history is not available: no verified store-wide exclusive lock or safe connection to its existing native writer; per-conversation presence locks do not exclude new writers, and another server can lose history";

const CLAUDE_CLIENTS_OPEN: &str = "Close all Claude Code native clients and their children, then confirm nativeClientsClosed before deleting; an open CLI can write this history back";

pub(super) async fn delete(
    state: &ServerState,
    params: DeleteNativeSessionParams,
) -> Result<Value, String> {
    let identity = &params.identity;
    validate_deletion(identity, params.native_clients_closed)?;
    let lifecycle = state.session_lifecycle.lock().await;
    delete_locked(state, identity, &lifecycle, None).await
}

fn validate_deletion(
    identity: &NativeSessionIdentity,
    native_clients_closed: bool,
) -> Result<(), String> {
    super::validate_identity(identity)?;
    if super::codex_desktop::is_desktop(identity) {
        return Err(super::codex_desktop::DELETION_UNAVAILABLE.into());
    }
    // Claude's desktop store: only what its app no longer lists, decided from
    // the record itself (`delete_hidden_desktop`).
    if super::claude::is_desktop(identity) {
        return if native_clients_closed {
            Ok(())
        } else {
            Err(CLAUDE_CLIENTS_OPEN.into())
        };
    }
    // Validate before starting a process or looking outside the catalog.
    match identity.agent {
        AgentKind::Codex | AgentKind::Claude | AgentKind::Muse => validate_uuid(identity)?,
        AgentKind::Grok => {
            super::grok::reject_session_id(&identity.native_session_id)?;
        }
        AgentKind::Antigravity => {
            if identity.transport == synchord_protocol::SessionTransport::AntigravityServer {
                return validate_uuid(identity);
            }
            return Err(ANTIGRAVITY_UNAVAILABLE.into());
        }
    }
    if identity.agent == AgentKind::Claude && !native_clients_closed {
        return Err(CLAUDE_CLIENTS_OPEN.into());
    }
    Ok(())
}

/// Store identity is encoded by the catalog, never a client-supplied path.
fn source(identity: &NativeSessionIdentity) -> &str {
    if super::codex_desktop::is_desktop(identity) {
        return "desktop";
    }
    if super::claude::is_desktop(identity) {
        return "desktop";
    }
    if identity.agent == AgentKind::Antigravity {
        if identity.transport == SessionTransport::AntigravityServer {
            return "server";
        }
        for prefix in ["desktop:", "ide:", "remote:"] {
            if identity.native_session_id.starts_with(prefix) {
                return prefix;
            }
        }
        return "cli";
    }
    "default"
}

pub(super) async fn delete_many(
    state: &ServerState,
    params: DeleteNativeSessionsParams,
) -> Result<DeleteNativeSessionsResponse, String> {
    let first = params
        .identities
        .first()
        .ok_or("Select at least one native conversation to delete")?;
    if params.identities.len() > MAX_NATIVE_HISTORY_DELETE_MANY {
        return Err(format!(
            "Native history deletion accepts at most {MAX_NATIVE_HISTORY_DELETE_MANY} conversations per batch"
        ));
    }
    if params.identities.iter().any(|identity| {
        identity.agent != first.agent
            || identity.transport != first.transport
            || source(identity) != source(first)
    }) {
        return Err(
            "Select conversations from the same Agent and history source for one deletion batch"
                .into(),
        );
    }
    let lifecycle = state.session_lifecycle.lock().await;
    // Refuse a selected parent before attempting ANY member of the batch.
    for identity in &params.identities {
        if let Some(reason) = state
            .durable_store
            .lock()
            .await
            .native_attached_refusal(identity)
        {
            return Err(reason);
        }
    }
    let mut reader = BatchReader::default();
    let mut results = Vec::with_capacity(params.identities.len());
    for identity in params.identities {
        let result = match validate_deletion(&identity, params.native_clients_closed) {
            Ok(()) => delete_locked(state, &identity, &lifecycle, Some(&mut reader)).await,
            Err(error) => Err(error),
        };
        // Use the very same response, including Grok's legacy {success:true}
        // and a filesystem operation's partial-success warnings.
        results.push(
            match result.and_then(|value| serde_json::from_value(value).map_err(|e| e.to_string()))
            {
                Ok(response) => DeleteNativeSessionOutcome::Response { identity, response },
                Err(reason) => DeleteNativeSessionOutcome::Refused { identity, reason },
            },
        );
    }
    reader.close().await;
    Ok(DeleteNativeSessionsResponse { results })
}

/// One native writer per batch. Vendor-owned indexes stay behind that writer's
/// locks; their single-conversation APIs cannot safely be replaced by manual
/// index rewrites. Claude and Muse have no shared index we rewrite on deletion.
#[derive(Default)]
struct BatchReader {
    reader: Option<Result<super::peer::HistoryReader, String>>,
    codex: Option<Result<super::codex::DeletePeer, String>>,
}

impl BatchReader {
    async fn get(&mut self, agent: AgentKind) -> Result<&super::peer::HistoryReader, String> {
        if self.reader.is_none() {
            self.reader = Some(super::peer::HistoryReader::launch(agent).await);
        }
        self.reader
            .as_ref()
            .expect("initialized reader")
            .as_ref()
            .map_err(Clone::clone)
    }

    async fn codex(&mut self) -> Result<&super::codex::DeletePeer, String> {
        if self.codex.is_none() {
            self.codex = Some(super::codex::DeletePeer::open().await);
        }
        self.codex
            .as_ref()
            .expect("initialized Codex owner")
            .as_ref()
            .map_err(Clone::clone)
    }

    async fn close(self) {
        if let Some(Ok(peer)) = self.codex {
            peer.close().await;
        }
        if let Some(Ok(reader)) = self.reader {
            reader.close().await;
        }
    }
}

async fn delete_locked(
    state: &ServerState,
    identity: &NativeSessionIdentity,
    lifecycle: &tokio::sync::MutexGuard<'_, ()>,
    batch: Option<&mut BatchReader>,
) -> Result<Value, String> {
    if let Some(reason) = state
        .durable_store
        .lock()
        .await
        .native_attached_refusal(identity)
    {
        return Err(reason);
    }
    if identity.agent == AgentKind::Antigravity {
        return super::antigravity::delete_server_locked(state, identity, lifecycle).await;
    }
    // Opens reserve a launch, then release lifecycle while the CLI starts.
    // The reservation as well as a live handle must therefore be checked.
    let launching = state.launching.lock().await.clone();
    let opening = {
        let store = state.durable_store.lock().await;
        launching.keys().any(|id| {
            store.session(id).is_some_and(|session| {
                session.agent == identity.agent
                    && session.native_session_id == identity.native_session_id
            })
        })
    };
    if opening {
        return Err("This native conversation is opening in Synchord; close it before deleting its native history".into());
    }
    // Do not prune here. A just-restored journal can still say Exited while
    // its registered process is opening/ready. Keep the holder connection
    // until explicit close; Grok must delete on that very connection.
    let holder = state
        .sessions
        .lock()
        .await
        .values()
        .find(|session| {
            session.agent().id == identity.agent
                && session.native_session_id() == identity.native_session_id
        })
        .cloned();
    let result = match identity.agent {
        AgentKind::Grok => {
            // On Windows the check can distinguish the managed Job from a
            // second process even when both have this history open.
            if cfg!(windows) || holder.is_none() {
                super::grok::ensure_unheld(&identity.native_session_id).await?;
            }
            if let Some(holder) = holder {
                // The holding process has to accept the delete before the
                // files go, or its next prompt writes the directory again.
                holder.delete_open_grok_history().await?;
            } else {
                if super::grok::purge_subagent(&identity.native_session_id)? {
                    // A subagent id never reaches the vendor. Its delete answers
                    // success and leaves the directory.
                } else if let Some(batch) = batch
                    && super::grok::sandbox_of(&identity.native_session_id)
                        .await?
                        .is_none()
                {
                    super::grok::delete_on(
                        batch.get(AgentKind::Grok).await?,
                        &identity.native_session_id,
                    )
                    .await?;
                } else {
                    super::grok::delete(identity).await?;
                }
            }
            // Preserve the already-shipped Grok response.
            return Ok(json!({"success":true}));
        }
        AgentKind::Codex => {
            if holder.is_some() {
                return Err(
                    "Close this Codex conversation in Synchord before deleting its native history"
                        .into(),
                );
            }
            if let Some(batch) = batch {
                super::codex::delete_on(batch.codex().await?, identity).await?;
            } else {
                super::codex::delete(identity).await?;
            }
            DeleteNativeSessionResponse {
                success:true,
                operation:Some(NativeHistoryRemovalKind::Delete),
                reversible:Some(false),
                removed:vec!["Selected Codex rollout and native history entry".into()],
                retained:vec!["Synchord's saved conversation and journal".into()],
                warnings:vec!["Codex auxiliary logs/databases and child histories are outside this measured deletion scope".into()],
            }
        }
        AgentKind::Claude if super::claude::is_desktop(identity) => {
            super::claude::delete_hidden_desktop(state, identity).await?
        }
        AgentKind::Claude => {
            if holder.is_some() {
                return Err("Close this Claude Code conversation in Synchord before deleting its native history".into());
            }
            super::claude::pending_fork_refusal(state, &identity.native_session_id).await?;
            // Another Claude Code holding it would write it back.
            if let Some(open) = super::claude::config_dir()
                .and_then(|config| super::claude::live::holders(&config))
                .and_then(|mut found| found.remove(&identity.native_session_id))
            {
                return Err(open.said());
            }
            super::claude::delete(identity).await?
        }
        AgentKind::Muse => {
            if holder.is_some() {
                return Err("Close this Muse Code conversation in Synchord before deleting its native history.".into());
            }
            super::muse::delete(identity).await?
        }
        _ => unreachable!("unsupported Agents were refused before lifecycle"),
    };
    serde_json::to_value(result).map_err(|error| error.to_string())
}

pub(super) fn validate_uuid(identity: &NativeSessionIdentity) -> Result<(), String> {
    let id = &identity.native_session_id;
    if uuid::Uuid::parse_str(id).is_ok_and(|uuid| uuid.hyphenated().to_string() == *id) {
        Ok(())
    } else {
        Err("Native history deletion requires the canonical conversation UUID".into())
    }
}
