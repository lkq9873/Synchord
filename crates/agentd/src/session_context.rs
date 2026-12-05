//! Read-only context observations. Kept outside the transcript and never sent as prompts.
use crate::{ServerState, session::SessionHandle};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use synchord_protocol::{
    CompactSessionResponse, RpcClient, RpcRequest, SessionCommandAction, SessionContextParams,
    SessionContextReading, SessionId, SessionRuntimeState, SessionSnapshot,
};
use tokio::sync::Mutex;
mod estimate;
pub(crate) const DIRECTORY: &str = "context";

pub(crate) fn prune_except(root: &Path, retained: &[SessionId]) -> std::io::Result<()> {
    let folder = root.join(DIRECTORY);
    if !folder.exists() {
        return Ok(());
    }
    let keep = retained
        .iter()
        .map(filename)
        .collect::<std::collections::HashSet<_>>();
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        if entry.file_type()?.is_file()
            && !keep.contains(&entry.file_name().to_string_lossy().into_owned())
        {
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

pub(crate) fn empty(id: SessionId) -> SessionContextReading {
    SessionContextReading {
        session_id: id,
        observed_at_unix_ms: None,
        stale: true,
        unavailable_reason: Some(
            "The Agent has not reported context for this conversation.".into(),
        ),
        used_tokens: None,
        window_tokens: None,
        auto_compact_tokens: None,
        auto_compact_percent: None,
        auto_compact_enabled: None,
        pressure: None,
        categories: vec![],
        details: vec![],
        last_usage: None,
        total_usage: None,
        cost: None,
        credits_micros: None,
        usage_groups: vec![],
        children: vec![],
        message_count: None,
        tool_call_count: None,
        compaction_count: None,
        compaction: None,
        compact_supported: false,
        compact_refusal: Some(
            "Open the conversation to check its native compaction support.".into(),
        ),
        notes: vec![],
    }
}

#[derive(Clone)]
pub(crate) struct Tracker {
    root: PathBuf,
    state: Arc<Mutex<Record>>,
}
#[derive(Clone, Deserialize, Serialize)]
struct Record {
    reading: SessionContextReading,
    #[serde(default)]
    after_seq: u64,
    #[serde(default)]
    summary_tokens: Option<u64>,
}
fn filename(id: &SessionId) -> String {
    format!("{}.json", crate::event_journal::encoded_session_id(id))
}
fn load(root: &Path, id: &SessionId) -> Record {
    let path = root.join(DIRECTORY).join(filename(id));
    let mut record = std::fs::metadata(&path)
        .ok()
        .filter(|m| m.len() <= 1024 * 1024)
        .and_then(|_| std::fs::read(path).ok())
        .and_then(|v| serde_json::from_slice::<Record>(&v).ok())
        .filter(|v| v.reading.session_id == *id)
        .unwrap_or_else(|| Record {
            reading: empty(id.clone()),
            after_seq: 0,
            summary_tokens: None,
        });
    record.reading.stale = true;
    record.reading.compact_refusal =
        Some("Open the conversation to check its native compaction support.".into());
    record
}
impl Tracker {
    pub(crate) fn new(root: &Path, id: &SessionId) -> Self {
        Self {
            root: root.into(),
            state: Arc::new(Mutex::new(load(root, id))),
        }
    }
    pub(crate) async fn reading(&self) -> SessionContextReading {
        self.state.lock().await.reading.clone()
    }
    pub(crate) async fn update(
        &self,
        desktop: &RpcClient,
        snapshot: &SessionSnapshot,
        change: impl FnOnce(&mut SessionContextReading),
    ) -> SessionContextReading {
        let mut state = self.state.lock().await;
        let old = state.reading.clone();
        capabilities(&mut state.reading, snapshot);
        change(&mut state.reading);
        state.reading.stale = false;
        if state.reading.used_tokens.is_some() {
            state.reading.unavailable_reason = None;
        }
        let after = state.after_seq;
        let summary = state.summary_tokens;
        if state.reading.categories.is_empty()
            || state.reading.categories.iter().all(|c| c.estimated)
        {
            let events = crate::event_journal::read_session(&self.root, &snapshot.session_id);
            estimate::apply(&mut state.reading, &events, after, summary);
        }
        if state.reading != old {
            state.reading.observed_at_unix_ms = Some(crate::session_context::now());
            let folder = self.root.join(DIRECTORY);
            let saved = std::fs::create_dir_all(&folder).and_then(|_| {
                crate::persistence::write_atomically(
                    &folder,
                    &filename(&snapshot.session_id),
                    &serde_json::to_vec(&*state)?,
                )
            });
            if let Err(error) = saved {
                eprintln!("context observation was not saved: {error}");
            }
            let _ = desktop
                .notify(
                    "session.contextChanged",
                    serde_json::to_value(&state.reading).expect("context serializes"),
                )
                .await;
        }
        state.reading.clone()
    }
    /// A successful native boundary, not an admission ack. Historical text before it is excluded.
    pub(crate) async fn compacted(&self, seq: u64, summary: Option<&str>) {
        let mut state = self.state.lock().await;
        state.after_seq = seq;
        state.summary_tokens = summary.map(|s| (s.chars().count() as u64).div_ceil(4));
    }
}
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u64::MAX as u128) as u64
}
fn capabilities(reading: &mut SessionContextReading, snapshot: &SessionSnapshot) {
    reading.compact_supported = snapshot
        .commands
        .iter()
        .any(|c| matches!(c.action, SessionCommandAction::CompactSession));
    reading.compact_refusal = if !reading.compact_supported {
        Some("This Agent transport does not offer native context compaction.".into())
    } else if snapshot.runtime == SessionRuntimeState::Running {
        Some("Stop the running turn before compacting this conversation.".into())
    } else if snapshot.runtime != SessionRuntimeState::Ready {
        Some("The conversation is not ready; reopen it before compacting.".into())
    } else {
        None
    };
}
impl SessionHandle {
    async fn context_read(&self) -> Result<SessionContextReading, String> {
        match self {
            Self::Codex(s) => s.read_context().await,
            Self::Claude(s) => s.read_context().await,
            Self::Acp(s) => s.read_context().await,
            Self::MuseMsp(s) => s.read_context().await,
            Self::AntigravityServer(s) => s.read_context().await,
        }
    }
    async fn compact_context(&self) -> Result<CompactSessionResponse, String> {
        let snapshot = self.snapshot().await;
        let mut reading = empty(snapshot.session_id.clone());
        capabilities(&mut reading, &snapshot);
        if let Some(reason) = reading.compact_refusal {
            return Err(reason);
        }
        match self {
            Self::Codex(s) => s.compact_context().await,
            Self::MuseMsp(s) => s.compact_context().await,
            Self::Claude(_) | Self::Acp(_) => {
                let turn = self
                    .start_turn(
                        crate::attachments::PreparedTurn::with_skill(
                            "/compact".into(),
                            vec![],
                            None,
                        )?
                        .with_source(crate::TurnSource::UserAction),
                    )
                    .await?;
                Ok(CompactSessionResponse {
                    session_id: snapshot.session_id,
                    state: "accepted".into(),
                    turn_id: Some(turn),
                    reason: None,
                })
            }
            Self::AntigravityServer(s) => s.compact_context().await,
        }
    }
}
async fn compact_request(
    state: &Arc<ServerState>,
    id: &SessionId,
) -> Result<CompactSessionResponse, (i32, String)> {
    let _starting = crate::TurnStarting::new(state, id);
    let _lifecycle = state.session_lifecycle.lock().await;
    if state.schedules.owner(id).is_some() {
        return Err((
            -32002,
            "A scheduled run owns this conversation; stop it before compacting.".into(),
        ));
    }
    if state.runs.owns_active(id) {
        return Err((
            -32002,
            "An active collaboration run owns this conversation; stop it before compacting.".into(),
        ));
    }
    if crate::runs::readonly::contains(state.durable_store.lock().await.root(), id) {
        return Err((
            -32002,
            "This is a read-only run evaluator conversation.".into(),
        ));
    }
    let live = state
        .sessions
        .lock()
        .await
        .get(id)
        .cloned()
        .ok_or((-32001, "Open the conversation before compacting it.".into()))?;
    live.compact_context().await.map_err(|e| (-32002, e))
}
pub(crate) async fn handle_request(
    client: &RpcClient,
    state: &Arc<ServerState>,
    request: RpcRequest,
) -> crate::RequestOutcome {
    let result = match serde_json::from_value::<SessionContextParams>(request.params) {
        Err(e) => Err((-32602, format!("invalid params: {e}"))),
        Ok(params) => {
            let live = state.sessions.lock().await.get(&params.session_id).cloned();
            if request.method == "session.compact" {
                compact_request(state, &params.session_id)
                    .await
                    .map(|r| serde_json::to_value(r).expect("compact serializes"))
            } else {
                let store = state.durable_store.lock().await;
                if store.session(&params.session_id).is_none() {
                    Err((-32001, "session not found".into()))
                } else {
                    let root = store.root().to_path_buf();
                    drop(store);
                    let reading = match live {
                        Some(s) => match tokio::time::timeout(
                            std::time::Duration::from_secs(15),
                            s.context_read(),
                        )
                        .await
                        .unwrap_or_else(|_| {
                            Err("Context read timed out; cached observations are retained.".into())
                        }) {
                            Ok(r) => r,
                            Err(e) => {
                                let mut r = load(&root, &params.session_id).reading;
                                r.unavailable_reason = Some(e);
                                r
                            }
                        },
                        None => load(&root, &params.session_id).reading,
                    };
                    Ok(serde_json::to_value(reading).expect("context serializes"))
                }
            }
        }
    };
    match result {
        Ok(value) => client.respond_success(request.id, value).await?,
        Err((code, msg)) => client.respond_error(request.id, code, msg).await?,
    }
    Ok(true)
}
