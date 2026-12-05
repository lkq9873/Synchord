//! Native saved attached sides (0.169.0) and explicit temporary fallbacks.
use std::collections::VecDeque;

use synchord_protocol::{SessionEvent, SideConversation, SideConversationEventNotification};

use super::*;

const MAX_EVENTS: usize = 512;
const MAX_BYTES: usize = 1024 * 1024;
const MAX_PROMPT_BYTES: usize = 64 * 1024;

// Match the TUI's boundary semantics, including its restriction on inherited
// tasks and subagents. This instruction is part of the fork, not a user turn.
pub(super) const SIDE_INSTRUCTIONS: &str = "This is a temporary side conversation for questions and lightweight exploration. The inherited parent history is reference context only. Follow only requests made after this boundary; do not continue the parent's task, plans, pending tools, approvals, edits or goals. Do not spawn or interact with subagents. You may inspect files and run non-mutating checks. Change files, git state, permissions or configuration only if the user explicitly requests that change in this side conversation; keep it local to the request and avoid disrupting the parent. Do not seek broader access without such an explicit request.";

#[derive(Clone)]
pub(super) enum Events {
    Durable(EventJournal),
    Attached {
        journal: EventJournal,
        parent: crate::persistence::StoredSessionParent,
    },
    Temporary(Arc<MemoryEvents>),
}

pub(super) struct MemoryEvents {
    parent: SessionId,
    reason: String,
    state: Mutex<MemoryState>,
}

#[derive(Default)]
struct MemoryState {
    events: VecDeque<(SessionEvent, usize)>,
    bytes: usize,
    omitted_through: u64,
    closed: bool,
}

impl MemoryState {
    fn push(&mut self, event: SessionEvent) {
        let bytes = serde_json::to_vec(&event).map_or(MAX_BYTES + 1, |v| v.len());
        self.bytes += bytes;
        self.events.push_back((event, bytes));
        while self.bytes > MAX_BYTES || self.events.len() > MAX_EVENTS {
            let (event, bytes) = self.events.pop_front().expect("over capacity");
            self.bytes -= bytes;
            self.omitted_through = event.seq;
        }
    }
}

impl Events {
    pub(super) fn is_run_reader(&self) -> bool {
        matches!(self, Self::Durable(journal) | Self::Attached {journal, ..} if crate::runs::readonly::journal(journal))
    }
    pub(super) fn tool_outputs(&self) -> Option<crate::tool_outputs::ToolOutputStore> {
        match self {
            Self::Durable(journal) | Self::Attached { journal, .. } => Some(journal.tool_outputs()),
            Self::Temporary(_) => None,
        }
    }
    /// The conversation's record, oldest first; a temporary one keeps none.
    pub(super) fn recorded(
        &self,
        session: &synchord_protocol::SessionId,
    ) -> Option<Vec<SessionEvent>> {
        match self {
            Self::Durable(journal) | Self::Attached { journal, .. } => {
                Some(crate::event_journal::read_session(journal.root(), session))
            }
            Self::Temporary(_) => None,
        }
    }

    pub(super) fn tool_images(&self) -> Option<crate::tool_images::ToolImageStore> {
        match self {
            Self::Durable(journal) | Self::Attached { journal, .. } => Some(journal.tool_images()),
            Self::Temporary(_) => None,
        }
    }

    pub(super) async fn emit(
        &self,
        snapshot: &Mutex<SessionSnapshot>,
        desktop: &RpcClient,
        turn_id: Option<TurnId>,
        kind: SessionEventKind,
    ) {
        let Self::Temporary(memory) = self else {
            if let Self::Durable(journal) | Self::Attached { journal, .. } = self {
                journal.emit(snapshot, desktop, turn_id, kind).await;
            }
            return;
        };
        let mut state = memory.state.lock().await;
        if state.closed {
            return;
        }
        state.closed = matches!(kind, SessionEventKind::AgentExited { .. });
        let event = {
            let mut snapshot = snapshot.lock().await;
            let event = SessionEvent {
                session_id: snapshot.session_id.clone(),
                seq: snapshot.seq + 1,
                turn_id,
                event: kind,
            };
            snapshot.apply_event(&event);
            let excess = snapshot.turns.len().saturating_sub(MAX_EVENTS);
            snapshot.turns.drain(..excess);
            event
        };
        state.push(event.clone());
        drop(state);
        // No journal, snapshot file, event tap or durable session notification.
        let _ = desktop
            .notify(
                "session.sideEvent",
                serde_json::to_value(SideConversationEventNotification {
                    parent_session_id: memory.parent.clone(),
                    event,
                })
                .expect("side event serializes"),
            )
            .await;
    }
}

pub(crate) fn validate_prompt(prompt: &str) -> Result<(), String> {
    if prompt.trim().is_empty() || prompt.len() > MAX_PROMPT_BYTES {
        return Err("A side question must contain text and be at most 64 KiB.".into());
    }
    // The temporary surface has no command routing UI yet. In particular,
    // nested /side, goals, reviews and workspace mutations are not model text.
    if slash_command_name(prompt).is_some() {
        return Err("Send a question in the side conversation; slash commands belong to the parent controls.".into());
    }
    Ok(())
}

impl CodexSession {
    pub(crate) async fn has_side(&self) -> bool {
        let mut slot = self.side.lock().await;
        if slot
            .as_ref()
            .is_some_and(|side| side.closing.load(Ordering::Relaxed) || !side.hold.host().running())
        {
            slot.take();
        }
        slot.is_some()
    }

    /// Passive lookup under the lifecycle gate, including after a desktop reload.
    pub(crate) async fn current_side(&self) -> Result<Option<SideConversation>, String> {
        let mut slot = self.side.lock().await;
        let live = crate::runtime_is_live(&self.snapshot.lock().await.runtime);
        if self.closing.load(Ordering::Relaxed)
            || !self.hold.host().running()
            || !live
            || self
                .current_turn
                .lock()
                .await
                .as_ref()
                .is_some_and(|turn| turn.review)
        {
            return Ok(None);
        }
        let Some(side) = slot.as_ref() else {
            return Ok(None);
        };
        if side.closing.load(Ordering::Relaxed) || !side.hold.host().running() {
            slot.take();
            return Ok(None);
        }
        let view = side.side_view(0).await?;
        Ok(crate::runtime_is_live(&view.snapshot.runtime).then_some(view))
    }

    /// Called under the parent's side-operation lock and the lifecycle gate.
    async fn fork_side(&self, side_id: SessionId, save: bool) -> Result<Self, String> {
        if self.closing.load(Ordering::Relaxed) || !self.hold.host().running() {
            return Err("The parent Codex conversation is no longer running.".into());
        }
        if matches!(
            self.event_journal,
            Events::Temporary(_) | Events::Attached { .. }
        ) {
            return Err("A side conversation cannot open another side conversation.".into());
        }
        if self
            .current_turn
            .lock()
            .await
            .as_ref()
            .is_some_and(|turn| turn.review)
        {
            return Err("Side conversations are unavailable during a Codex review.".into());
        }
        let parent = self.snapshot().await;
        let append_system_prompt = self.saved_prompt(&parent.session_id)?;
        let mut reason =
            "This side was requested as temporary; it cannot be reopened after closing.".to_owned();
        let mut saved = false;
        if save && !self.event_journal.is_run_reader() {
            let info = timeout(
                Duration::from_secs(10),
                self.rpc.call(
                    "thread/read",
                    json!({"threadId":self.native_thread_id.as_ref(),"includeTurns":false}),
                ),
            )
            .await
            .map_err(|_| "Codex source history read timed out; no side was opened.".to_owned())?
            .map_err(|e| format!("Codex could not verify the side source: {e}"))?;
            let source = info
                .get("thread")
                .filter(|v| {
                    v.get("id").and_then(Value::as_str) == Some(self.native_thread_id.as_ref())
                })
                .ok_or("Codex returned a different side source; no side was opened.")?;
            saved = source["ephemeral"] == false
                && source["historyMode"] == "paginated"
                && source
                    .get("path")
                    .and_then(Value::as_str)
                    .is_some_and(|p| !p.is_empty());
            reason = "Codex did not report a saved local paginated source; this side is temporary and cannot be reopened after closing.".into();
        } else if save {
            reason = "This is a read-only run; its side stays temporary and read-only.".into();
        }
        let mut boundary = if saved {
            SIDE_INSTRUCTIONS.replace("temporary", "saved")
        } else {
            SIDE_INSTRUCTIONS.to_owned()
        };
        let mut developer_instructions =
            instructions::for_side(append_system_prompt.as_deref(), &boundary);
        let model = self.model.lock().await.clone();
        let effort = self.effort.lock().await.clone();
        let speed = *self.speed.lock().await;
        let tier = self
            .models
            .iter()
            .find(|candidate| candidate.id == model)
            .and_then(|candidate| candidate.speeds.request_value(speed))
            .unwrap_or("default");
        let mode = self.mode.lock().await.clone();
        let permission = self.permission.lock().await.clone();
        let mut params = json!({
            "threadId": self.native_thread_id.as_ref(), "ephemeral": !saved,
            "excludeTurns": true,
            "model": model, "serviceTier": tier,
            "config": {"model_reasoning_effort": effort, "features.multi_agent": false},
            "developerInstructions": developer_instructions.as_ref()
        });
        if let Some(web_search) = self.web_search_mode {
            params["config"]["web_search"] = json!(web_search);
        }
        let directories = self.directories.lock().await.clone();
        if let Some(directories) = &directories {
            params["runtimeWorkspaceRoots"] =
                json!(super::workspace_roots(&parent.workspace_path, directories));
        }
        if let Some(policy) = codex_permission(&permission) {
            params["approvalPolicy"] = json!(policy.approval_policy);
            params["approvalsReviewer"] = json!(policy.approvals_reviewer);
            params["sandbox"] = json!(if policy.full_access {
                "danger-full-access"
            } else {
                "workspace-write"
            });
        }
        if saved {
            params["attachToSource"] = json!(true);
        }
        if self.event_journal.is_run_reader() {
            params["approvalPolicy"] = json!("never");
            params["approvalsReviewer"] = json!("user");
            params["sandbox"] = json!("read-only");
        }
        let hold = SharedHost::acquire(host_spec())
            .await
            .map_err(|e| e.to_string())?;
        if !Arc::ptr_eq(hold.host(), self.hold.host()) {
            return Err("The parent app-server exited; reopen the parent before starting a side conversation.".into());
        }
        let _preparing = self.hold.host().prepare_thread();
        let first = timeout(
            Duration::from_secs(30),
            self.rpc.call("thread/fork", params.clone()),
        )
        .await
        .map_err(|_| "Codex side fork timed out; inspect saved sides before retrying.")?;
        let result = match first {
            Err(error)
                if saved
                    && (error
                        .to_string()
                        .contains("attached threads is not supported yet")
                        || error.to_string().contains("Method not found")) =>
            {
                saved = false;
                reason = "This Codex store does not support saved attached sides; this side is temporary and cannot be reopened after closing.".into();
                params["ephemeral"] = json!(true);
                params
                    .as_object_mut()
                    .expect("fork params")
                    .remove("attachToSource");
                boundary = SIDE_INSTRUCTIONS.to_owned();
                developer_instructions =
                    instructions::for_side(append_system_prompt.as_deref(), &boundary);
                params["developerInstructions"] = json!(developer_instructions.as_ref());
                timeout(
                    Duration::from_secs(30),
                    self.rpc.call("thread/fork", params),
                )
                .await
                .map_err(|_| "Codex temporary side fork timed out")?
                .map_err(|e| format!("Codex could not open a temporary side: {e}"))?
            }
            Err(error) => {
                return Err(
                    if error.to_string().contains("no rollout found for thread id") {
                        "Codex has no saved history for this parent yet. Send a message in the parent before opening a side conversation.".into()
                    } else {
                        format!("Codex could not open a side conversation: {error}")
                    },
                );
            }
            Ok(result) => result,
        };
        let native = result
            .pointer("/thread/id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty() && *id != self.native_thread_id.as_ref())
            .ok_or("Codex did not return a separate side thread")?
            .to_owned();
        if hold.host().holds_thread(&native) {
            return Err("Codex returned a thread already owned by another conversation; it was not closed or changed.".into());
        }
        hold.host().root(&native);
        let opened = OpenedThread {
            rpc: self.rpc.clone(),
            thread: Some(native.clone()),
        };
        if result.pointer("/thread/ephemeral").and_then(Value::as_bool) != Some(!saved)
            || result
                .pointer("/thread/forkedFromId")
                .and_then(Value::as_str)
                != Some(self.native_thread_id.as_ref())
            || (saved
                && (result
                    .pointer("/thread/attachedToThreadId")
                    .and_then(Value::as_str)
                    != Some(self.native_thread_id.as_ref())
                    || result
                        .pointer("/thread/path")
                        .and_then(Value::as_str)
                        .is_none_or(str::is_empty)))
        {
            return Err(if saved {
                "Codex did not confirm a saved attached fork of this parent."
            } else {
                "Codex did not confirm an ephemeral fork of this parent."
            }
            .into());
        }
        // Codex can reuse the fork's inherited developer message (0.171.0).
        // Place the boundary after that history even for in-memory forks.
        if let Err(error) = self.inject_side_boundary(&native, &boundary, saved).await {
            if !saved {
                return Err(format!(
                    "Could not prepare temporary side {native}: {error}. No question was submitted."
                ));
            }
            let cleaned = matches!(timeout(Duration::from_secs(10), self.rpc.call("thread/delete",json!({"threadId":native}))).await, Ok(Ok(value)) if value.is_object());
            return Err(format!(
                "Could not prepare saved side {native}: {error}. No question was submitted. {}",
                if cleaned {
                    "The unused new native side was deleted.".to_owned()
                } else {
                    format!(
                        "Cleanup could not be confirmed; native side {native} may remain in native history. Inspect it before retrying."
                    )
                }
            ));
        }
        let native_permission = Arc::new(NativePermission::from_resume(&result)?);
        let permission = native_permission.mode_id.to_owned();
        let mut options =
            codex_config_options(&self.models, &model, &effort, &mode, &permission, speed)?;
        native_permission.decorate(&mut options);
        let identity = SessionIdentity {
            session_id: side_id,
            attached_to: None,
            workspace_root: parent.workspace_root,
            native_session_id: None,
            transport: parent.transport,
            restored_snapshot: None,
            allow_replacement: false,
        };
        let events = if saved {
            let Events::Durable(source_journal) = &self.event_journal else {
                return Err("Only a durable parent can save a side.".into());
            };
            let journal = EventJournal::open(source_journal.root(), identity.session_id.clone())
                .map_err(|e| format!("Could not save side {native}: {e}"))?
                .with_side_parent(parent.session_id.clone())
                .with_file_diffs();
            Events::Attached {
                journal,
                parent: crate::persistence::StoredSessionParent {
                    session_id: parent.session_id.clone(),
                    native_session_id: self.native_thread_id.to_string(),
                    native_history: true,
                },
            }
        } else {
            Events::Temporary(Arc::new(MemoryEvents {
                parent: parent.session_id.clone(),
                reason,
                state: Mutex::new(MemoryState::default()),
            }))
        };
        let inbox = hold.claim(&native, ("thread/unsubscribe", json!({"threadId": native})))?;
        opened.keep();
        hold.launched();
        let session = Self {
            web_search_mode: self.web_search_mode,
            developer_instructions: Some(developer_instructions),
            rpc: self.rpc.clone(),
            native_thread_id: native.into(),
            fresh_native_thread: false,
            agent: self.agent.clone(),
            snapshot: Arc::new(Mutex::new(crate::session::initial_session_snapshot(
                &identity,
                parent.workspace_path,
                options,
                Vec::new(),
                crate::session::SessionCapabilities {
                    accepts_image_prompts: false,
                    image_input_supported: None,
                    file_input_media_types: &[],
                    accepts_turn_steering: false,
                    rewinds_conversation: false,
                    rewinds_files_with_conversation: false,
                },
            ))),
            event_delivery: Arc::new(Mutex::new(())),
            current_turn: Arc::new(Mutex::new(None)),
            turn_model: Arc::default(),
            cancel_requested: Arc::new(Mutex::new(None)),
            active_tools: Arc::new(Mutex::new(
                events
                    .tool_outputs()
                    .map(ActiveTools::new)
                    .unwrap_or_default(),
            )),
            background_tasks: Arc::new(background_tasks::BackgroundTasks::default()),
            hold,
            closing: Arc::new(AtomicBool::new(false)),
            released: Arc::new(AtomicBool::new(false)),
            stopped: Arc::new(tokio::sync::Notify::new()),
            pending_permissions: Arc::new(Mutex::new(HashMap::new())),
            desktop_tools: self.desktop_tools,
            pending_tool_calls: Arc::new(Mutex::new(HashMap::new())),
            desktop_calls: Arc::new(Mutex::new(HashMap::new())),
            desktop_tool_owners: Default::default(),
            desktop_grants: crate::desktop_tools::DesktopGrants::default(),
            team: None,
            team_thread: None,
            desktop: self.desktop.clone(),
            inputs: crate::user_input::Inputs::default(),
            models: self.models.clone(),
            model: Arc::new(Mutex::new(model)),
            effort: Arc::new(Mutex::new(effort)),
            mode: Arc::new(Mutex::new(mode)),
            permission: Arc::new(Mutex::new(permission)),
            native_permission: Some(native_permission),
            directories: Arc::new(Mutex::new(directories)),
            speed: Arc::new(Mutex::new(speed)),
            latest_usage: Arc::new(Mutex::new(None)),
            attributed_usage: Arc::new(Mutex::new(None)),
            subagent_replies: Arc::new(Mutex::new(HashMap::new())),
            subagent_models: Arc::new(Mutex::new(super::subagents::Models::default())),
            auto_review_denials: Arc::default(),
            imports: Arc::default(),
            proposed_plan: Arc::default(),
            notices: Arc::default(),
            event_journal: events,
            side: Arc::new(Mutex::new(None)),
        };
        if let Events::Attached { journal, .. } = &session.event_journal
            && let Err(error) = journal.compact(&session.snapshot().await)
        {
            session.close().await;
            return Err(format!(
                "Could not checkpoint saved side {}: {error}",
                session.native_thread_id
            ));
        }
        tokio::spawn(run_inbox(session.clone(), inbox));
        tokio::spawn(monitor_host(session.clone()));
        tokio::spawn(background_tasks::observe(session.clone()));
        Ok(session)
    }

    async fn inject_side_boundary(
        &self,
        native: &str,
        boundary: &str,
        saved: bool,
    ) -> Result<(), String> {
        let response = timeout(
            Duration::from_secs(10),
            self.rpc.call(
                "thread/inject_items",
                json!({"threadId":native,"items":[
                    {"type":"message","role":"developer","content":[{"type":"input_text","text":format!("<side_conversation>\n{boundary}\n</side_conversation>")}]},
                    {"type":"message","role":"user","content":[{"type":"input_text","text":format!("Side conversation boundary.\n\n{boundary}")}]}]
                }),
            ),
        )
        .await
        .map_err(|_| "native boundary preparation timed out".to_owned())?;
        match response {
            Ok(value) if value.is_object() => Ok(()),
            Ok(_) => Err("Codex did not confirm the side boundary".to_owned()),
            // Older app-servers opened temporary sides with the fork's
            // developerInstructions alone.
            Err(synchord_protocol::RpcTransportError::Remote {
                code: METHOD_NOT_FOUND,
                ..
            }) if !saved => Ok(()),
            Err(error) => Err(error.to_string()),
        }
    }

    pub(crate) async fn open_side(
        &self,
        prompt: Option<String>,
        side_id: SessionId,
        save: bool,
    ) -> Result<(SideConversation, Option<TurnId>), String> {
        if let Some(prompt) = &prompt {
            validate_prompt(prompt)?;
        }
        let mut slot = self.side.lock().await;
        if slot
            .as_ref()
            .is_some_and(|side| side.closing.load(Ordering::Relaxed) || !side.hold.host().running())
        {
            slot.take();
        }
        if slot.is_some() {
            return Err(
                "This parent already has a side conversation; close it before opening another."
                    .into(),
            );
        }
        let side = self.fork_side(side_id, save).await?;
        let turn = if let Some(prompt) = prompt {
            match side.send_side_prompt(prompt).await {
                Ok(turn) => Some(turn),
                Err(error) => {
                    side.close().await;
                    return Err(error);
                }
            }
        } else {
            None
        };
        let view = side.side_view(0).await?;
        *slot = Some(side);
        Ok((view, turn))
    }

    pub(crate) async fn side_session(&self, id: &SessionId) -> Result<Self, String> {
        let slot = self.side.lock().await;
        let side = slot
            .as_ref()
            .ok_or("This side conversation has closed or was lost when agentd restarted.")?;
        if side.id().await != *id {
            return Err(
                "The side conversation does not belong to this parent or has been replaced.".into(),
            );
        }
        Ok(side.clone())
    }

    pub(crate) async fn close_side(&self, id: &SessionId) -> Result<bool, String> {
        let mut slot = self.side.lock().await;
        let Some(side) = slot.as_ref() else {
            return Ok(false);
        };
        if side.id().await != *id {
            return Err(
                "The side conversation does not belong to this parent or has been replaced.".into(),
            );
        }
        let side = slot.take().expect("checked side");
        side.close().await;
        Ok(true)
    }

    pub(crate) async fn send_side_prompt(&self, prompt: String) -> Result<TurnId, String> {
        validate_prompt(&prompt)?;
        if self.closing.load(Ordering::Relaxed) || !self.hold.host().running() {
            return Err("This side conversation has closed.".into());
        }
        let prepared = crate::attachments::PreparedTurn::with_skill(prompt, Vec::new(), None)?;
        self.start_turn(prepared.into_native()).await
    }

    /// Roll back only an owned, unused saved fork when its local index could
    /// not be written. Keep the original app-server through the close.
    pub(crate) async fn discard_unused_saved_side(&self) -> Result<(), String> {
        if self.saved_side_parent().is_none()
            || !self.snapshot().await.turns.is_empty()
            || self.current_turn.lock().await.is_some()
        {
            return Err("The side is not an unused saved fork; its history was retained.".into());
        }
        let hold = SharedHost::acquire(host_spec())
            .await
            .map_err(|e| e.to_string())?;
        if !Arc::ptr_eq(hold.host(), self.hold.host()) {
            return Err("The original app-server exited; native cleanup was not attempted.".into());
        }
        hold.launched();
        self.close().await;
        let cleanup = async {
            if hold.host().holds_thread(&self.native_thread_id) {
                return Err("The side still has a native owner.".to_owned());
            }
            let value = timeout(
                Duration::from_secs(10),
                self.rpc.call(
                    "thread/delete",
                    json!({"threadId":self.native_thread_id.as_ref()}),
                ),
            )
            .await
            .map_err(|_| "Unused side cleanup timed out".to_owned())?
            .map_err(|e| e.to_string())?;
            if !value.is_object() {
                return Err("Codex did not confirm unused side cleanup.".into());
            }
            Ok(())
        }
        .await;
        hold.release().await;
        cleanup
    }

    pub(crate) fn saved_side_parent(&self) -> Option<&crate::persistence::StoredSessionParent> {
        match &self.event_journal {
            Events::Attached { parent, .. } => Some(parent),
            _ => None,
        }
    }

    pub(crate) async fn adopt_saved_side(&self, side: Self) -> Result<(), String> {
        let mut slot = self.side.lock().await;
        if let Some(current) = slot.as_ref()
            && !current.closing.load(Ordering::Relaxed)
            && current.hold.host().running()
            && current.id().await != side.id().await
        {
            return Err("Close the current side before reopening another saved side.".into());
        }
        *slot = Some(side);
        Ok(())
    }

    pub(crate) async fn side_view(&self, after: u64) -> Result<SideConversation, String> {
        let _delivery = self.event_delivery.lock().await;
        match &self.event_journal {
            Events::Attached { journal, parent } => {
                let page = journal.read_after(after).map_err(|e| e.to_string())?;
                let snapshot = self.snapshot().await;
                Ok(crate::saved_sides::replay_view(
                    &parent.session_id,
                    snapshot,
                    page,
                    after,
                ))
            }
            Events::Temporary(memory) => {
                let state = memory.state.lock().await;
                Ok(SideConversation {
                    parent_session_id: memory.parent.clone(),
                    snapshot: self.snapshot().await,
                    events: state
                        .events
                        .iter()
                        .filter(|(event, _)| event.seq > after)
                        .map(|(event, _)| event.clone())
                        .collect(),
                    events_omitted: state.omitted_through > after,
                    retention: Some(synchord_protocol::SideConversationRetention::Temporary {
                        reason: memory.reason.clone(),
                    }),
                })
            }
            Events::Durable(_) => Err("Not a side conversation.".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(seq: u64, text: String) -> SessionEvent {
        SessionEvent {
            session_id: SessionId::new(),
            seq,
            turn_id: None,
            event: SessionEventKind::AgentMessageChunk { text },
        }
    }

    #[test]
    fn memory_replay_bounds_both_event_count_and_bytes_and_reports_the_gap() {
        let mut state = MemoryState::default();
        for seq in 1..=(MAX_EVENTS as u64 + 10) {
            state.push(event(seq, "chunk".into()));
        }
        assert_eq!(state.events.len(), MAX_EVENTS);
        assert_eq!(state.omitted_through, 10);
        let seq = MAX_EVENTS as u64 + 11;
        state.push(event(seq, "x".repeat(MAX_BYTES)));
        assert!(state.events.is_empty());
        assert_eq!(state.bytes, 0);
        assert_eq!(state.omitted_through, seq);
        state.push(event(seq + 1, "new answer".into()));
        assert_eq!(state.events.front().unwrap().0.seq, seq + 1);
    }

    #[test]
    fn temporary_input_refuses_nested_commands_and_oversized_questions() {
        for prompt in ["/side x", "/btw x", " / SIDE x", "/goal x", " "] {
            assert!(validate_prompt(prompt).is_err());
        }
        assert!(validate_prompt(&"x".repeat(MAX_PROMPT_BYTES + 1)).is_err());
        assert!(validate_prompt("What does /btw do?").is_ok());
    }
}
