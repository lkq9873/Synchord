use super::{notify, now, store::RunRecord};
use crate::{ServerState, session::SessionHandle};
use ring::digest::{Context, SHA256};
use std::{
    collections::HashSet,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};
use synchord_protocol::*;

struct Lease<'a> {
    schedules: &'a super::Schedules,
    session: SessionId,
    run: String,
}
impl Drop for Lease<'_> {
    fn drop(&mut self) {
        if self
            .schedules
            .restore_blocked
            .lock()
            .expect("schedule restore lock")
            .contains(&self.session)
        {
            return;
        }
        let mut leases = self.schedules.leases.lock().expect("schedule lease lock");
        if leases.get(&self.session) == Some(&self.run) {
            leases.remove(&self.session);
        }
    }
}
async fn lease<'a>(
    state: &'a ServerState,
    session: &SessionId,
    run: &str,
) -> Result<Lease<'a>, String> {
    let _lifecycle = state.session_lifecycle.lock().await;
    if crate::TurnStarting::count(state, session) > 0
        || state
            .durable_store
            .lock()
            .await
            .session(session)
            .is_some_and(|s| s.has_queued_prompts())
    {
        return Err("A message or configuration change of the user's goes first".into());
    }
    let mut leases = state.schedules.leases.lock().expect("schedule lease lock");
    if leases.contains_key(session) {
        return Err("Another scheduled run owns this conversation".into());
    }
    leases.insert(session.clone(), run.into());
    Ok(Lease {
        schedules: &state.schedules,
        session: session.clone(),
        run: run.into(),
    })
}
async fn live(state: &ServerState, id: &SessionId) -> Result<SessionHandle, String> {
    state
        .sessions
        .lock()
        .await
        .get(id)
        .cloned()
        .ok_or_else(|| "Scheduled conversation is no longer live".into())
}
fn current(option: &SessionConfigOption) -> Option<&str> {
    match &option.current_value {
        SessionConfigValue::String(v) => Some(v),
        _ => None,
    }
}

fn verify_selection(
    snapshot: &SessionSnapshot,
    selection: &ScheduledSelection,
) -> Result<(), String> {
    for (key, value) in [
        ("model", selection.model.as_deref()),
        ("reasoning_effort", selection.reasoning_effort.as_deref()),
        ("permission_mode", selection.permission_mode.as_deref()),
    ] {
        if let Some(value) = value
            && snapshot
                .config_options
                .iter()
                .find(|o| o.id == key)
                .and_then(current)
                != Some(value)
        {
            return Err(format!(
                "The Agent did not apply scheduled {key} value {value}; no prompt was sent"
            ));
        }
    }
    Ok(())
}

fn stopped(state: &ServerState, id: &str) -> Result<bool, String> {
    let r = state.schedules.store.get_run(id)?;
    let owner = state.schedules.store.get(&r.run.task_id)?;
    Ok(state.schedules.stopping.load(Ordering::Acquire)
        || r.stop_requested
        || owner.task.deleted
        || (!r.run.manual && owner.task.paused))
}

async fn setting(
    state: &Arc<ServerState>,
    id: &SessionId,
    key: &str,
    value: &str,
) -> Result<(), String> {
    let session = live(state, id).await?;
    let snapshot = session.snapshot().await;
    let option = snapshot
        .config_options
        .iter()
        .find(|o| o.id == key)
        .ok_or_else(|| format!("The Agent does not report the scheduled {key} control"))?;
    if current(option) == Some(value) {
        return Ok(());
    }
    if !option.choices.is_empty() && !option.choices.iter().any(|c| c.value == value) {
        return Err(format!(
            "The Agent no longer offers scheduled {key} value {value}"
        ));
    }
    let value = SessionConfigValue::String(value.into());
    if let Some(mode) = session.restart_mode(key, &value) {
        crate::restart_with_permission_mode(state, &state.desktop, id, mode, true)
            .await
            .map_err(|(_, e)| e)?;
    } else {
        session
            .set_config_option(key.into(), value)
            .await
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

async fn configure(
    state: &Arc<ServerState>,
    record: &RunRecord,
    id: &SessionId,
) -> Result<(), String> {
    let session = live(state, id).await?;
    let snapshot = session.snapshot().await;
    if snapshot.runtime != SessionRuntimeState::Ready
        || snapshot
            .turns
            .iter()
            .any(|t| t.status == TurnStatus::Running)
        || snapshot
            .goal
            .as_ref()
            .is_some_and(|g| g.status == GoalStatus::Active)
        || snapshot.tasks.as_ref().is_some_and(|tasks| {
            tasks.observing && tasks.live_background.iter().any(|task| !task.ambient)
        })
    {
        return Err("Conversation is busy or pursuing an active goal".into());
    }
    let desired = &record.definition.selection;
    let pairs = [
        ("permission_mode", desired.permission_mode.as_deref()),
        ("model", desired.model.as_deref()),
        ("reasoning_effort", desired.reasoning_effort.as_deref()),
    ];
    let changed = pairs
        .iter()
        .filter_map(|(id, value)| value.map(|value| (*id, value)))
        .any(|(id, value)| {
            snapshot
                .config_options
                .iter()
                .find(|o| o.id == id)
                .and_then(current)
                != Some(value)
        });
    if changed {
        // Saved before any process/configuration mutation, so recovery can put
        // the original settings back without a native model turn.
        state.schedules.store.update_run(&record.run.id, |r, _| {
            r.restore_options = Some(snapshot.config_options.clone());
            Ok(())
        })?;
        for (key, value) in pairs {
            if let Some(value) = value {
                setting(state, id, key, value).await?;
            }
        }
    }
    Ok(())
}

async fn restore(state: &Arc<ServerState>, run: &str) -> Result<(), String> {
    let record = state.schedules.store.get_run(run)?;
    let Some(options) = record.restore_options else {
        return Ok(());
    };
    let id = record
        .run
        .session_id
        .ok_or("Scheduled restoration has no conversation identity")?;
    let result = async {
        for key in ["permission_mode", "model", "reasoning_effort"] {
            if let Some(value) = options.iter().find(|o| o.id == key).and_then(current) {
                setting(state, &id, key, value).await?;
            }
        }
        Ok::<_, String>(())
    }
    .await;
    if let Err(e) = result {
        // Do not release a conversation to ordinary use in temporary permissions.
        // A later strict open will use the restored persisted options.
        let removed = state.sessions.lock().await.remove(&id);
        if let Some(session) = removed {
            session.close_and_wait().await;
        }
        restore_offline(state, &id, options).await?;
        state.schedules.store.update_run(run, |r, _| {
            r.restore_options = None;
            Ok(())
        })?;
        return Err(format!(
            "The run ended, but live settings restoration failed; its process was closed and saved settings restored: {e}"
        ));
    }
    state.schedules.store.update_run(run, |r, owner| {
        r.restore_options = None;
        if let Some(status) = r.terminal_status.take() {
            r.run.status = status;
            r.run.ended_at_unix_ms = Some(now());
            if status == ScheduledRunStatus::Completed {
                owner.last_output_digest = r.output_digest.clone();
            }
        }
        Ok(())
    })?;
    Ok(())
}

async fn restore_offline(
    state: &ServerState,
    id: &SessionId,
    options: Vec<SessionConfigOption>,
) -> Result<(), String> {
    let stored = state.durable_store.lock().await.session(id).cloned();
    let Some(stored) = stored else { return Ok(()) }; // Explicitly deleted conversations stay deleted.
    let root = &state.schedules.root;
    let durable = crate::session_snapshot::read_passive(root, id).map_err(|e| e.to_string())?;
    let replay = crate::event_journal::EventJournal::read_passive_all(root, id)
        .map_err(|e| e.to_string())?;
    let (snapshot, _, _) = crate::passive_sessions::recorded_view(&stored, durable, Some(replay));
    let snapshot = tokio::sync::Mutex::new(snapshot);
    let journal = crate::event_journal::EventJournal::open_existing(root, id.clone())
        .map_err(|e| e.to_string())?;
    journal
        .emit(
            &snapshot,
            &state.desktop,
            None,
            SessionEventKind::ConfigOptionsChanged {
                config_options: options,
            },
        )
        .await;
    journal
        .compact(&snapshot.lock().await.clone())
        .map_err(|e| e.to_string())
}

pub(super) async fn execute(state: &Arc<ServerState>, mut record: RunRecord) -> Result<(), String> {
    let run_id = record.run.id.clone();
    if stopped(state, &run_id)? {
        return cancel_and_notify(state, &record).await;
    }
    let id = match &record.definition.destination {
        ScheduledDestination::SameSession { session_id } => session_id.clone(),
        ScheduledDestination::NewSession {
            workspace_path,
            agent,
            transport,
            worktree,
        } => {
            let mut workspace = workspace_path.clone();
            if *worktree {
                let registered = {
                    let _mutation = state.worktree_mutation.lock().await;
                    let repository = crate::worktree::repository_state(&workspace).await?;
                    crate::worktree::create_registered(
                        &state.schedules.root,
                        workspace,
                        &repository.revision,
                        format!("synchord/schedule-{run_id}"),
                        None,
                        Some(ManagedWorktreeSource::Ref),
                        None,
                    )
                    .await?
                };
                // The project's setup runs outside the worktree lock, as
                // `git.worktree.create`'s does, and is recorded after.
                let created = match registered {
                    crate::worktree::CreatedManagedWorktree::Ready(response) => *response,
                    crate::worktree::CreatedManagedWorktree::PendingSetup { carried, pending } => {
                        let completed = pending.run().await;
                        let _mutation = state.worktree_mutation.lock().await;
                        completed
                            .into_create_response(&state.schedules.root, &[], carried)
                            .await?
                    }
                };
                workspace = created.worktree.workspace_path.clone();
                let setup_error = created
                    .worktree
                    .setup
                    .as_ref()
                    .filter(|result| result.status != WorktreeSetupStatus::Passed)
                    .map(crate::worktree::format_setup_failure);
                state.schedules.store.update_run(&run_id, |r, _| {
                    r.run.worktree_id = Some(created.worktree.id);
                    r.run.worktree_path = Some(workspace.clone());
                    Ok(())
                })?;
                if let Some(error) = setup_error {
                    return Err(error);
                }
            }
            if stopped(state, &run_id)? {
                return cancel_and_notify(state, &record).await;
            }
            let selection = &record.definition.selection;
            let created = Box::pin(crate::create_session(
                state,
                &state.desktop,
                CreateSessionParams {
                    workspace_path: Some(workspace),
                    agent: *agent,
                    transport: Some(*transport),
                    model: selection.model.clone(),
                    reasoning_effort: selection.reasoning_effort.clone(),
                    permission_mode: selection.permission_mode.clone(),
                    team: None,
                    web_search: None,
                    plugin_dir: None,
                    start_choices: None,
                    tool_restrictions: None,
                    append_system_prompt: None,
                    codex_project_trust: None,
                    project_id: None,
                    section_id: None,
                    projectless: false,
                },
                None,
            ))
            .await
            .map_err(|(_, e)| e)?;
            let id = created.snapshot.session_id;
            state.schedules.store.update_run(&run_id, |r, _| {
                r.run.session_id = Some(id.clone());
                Ok(())
            })?;
            id
        }
    };
    record.run.session_id = Some(id.clone());
    let _lease = lease(state, &id, &run_id).await?;
    let result = drive_conversation(state, &record, &id).await;
    let restored = restore(state, &run_id).await;
    if let Err(e) = restored {
        state
            .schedules
            .restore_blocked
            .lock()
            .expect("schedule restore lock")
            .insert(id.clone());
        let removed = state.sessions.lock().await.remove(&id);
        if let Some(session) = removed {
            session.close_and_wait().await;
        }
        state.schedules.store.update_run(&run_id, |r, _| {
            r.run.status = ScheduledRunStatus::Failed;
            r.terminal_status = None;
            r.run.detail = Some(e.clone());
            r.run.ended_at_unix_ms = Some(now());
            Ok(())
        })?;
        return Err(e);
    }
    result?;
    drop(_lease);
    let final_record = state.schedules.store.get_run(&run_id)?;
    notify(state, &final_record.run.task_id, Some(&final_record.run)).await;
    Ok(())
}

async fn drive_conversation(
    state: &Arc<ServerState>,
    record: &RunRecord,
    id: &SessionId,
) -> Result<(), String> {
    let run_id = &record.run.id;
    if stopped(state, run_id)? {
        return cancel_before_start(state, record).await;
    }
    let opened = Box::pin(crate::session_open::open(
        state,
        &state.desktop,
        OpenSessionParams {
            session_id: id.clone(),
            allow_replacement: false,
            defer_start: false,
        },
        true,
    ))
    .await
    .map_err(|(_, e)| e)?;
    if let Some(reason) = opened.unavailable_reason {
        return Err(reason);
    }
    if state
        .durable_store
        .lock()
        .await
        .session(id)
        .is_some_and(|s| s.has_queued_prompts())
    {
        return Err("A queued message of the user's goes first".into());
    }
    if matches!(
        &record.definition.destination,
        ScheduledDestination::SameSession { .. }
    ) {
        configure(state, record, id).await?;
    }
    let session = live(state, id).await?;
    let snapshot = session.snapshot().await;
    verify_selection(&snapshot, &record.definition.selection)?;
    let baseline = session.reported_tokens().await;
    let mut tap = crate::event_tap::filtered(id, Some(relevant));
    let turn = {
        let _admission = state.schedules.admission.lock().await;
        if stopped(state, run_id)? {
            return cancel_before_start(state, record).await;
        }
        // The prompt as the person wrote it. Wrapped in the task's name and
        // two ids, it showed so in the conversation, the phone and the
        // Agent's own history (seen in the first real run); the
        // turn's origin already names its task and run.
        let prompt = record.definition.prompt.clone();
        let skill = record
            .definition
            .selection
            .skill_id
            .as_ref()
            .map(|skill| SkillReference {
                session_id: id.clone(),
                id: skill.clone(),
            });
        let turn = Box::pin(crate::start_turn_now(
            state,
            id,
            prompt,
            Vec::new(),
            skill,
            crate::TurnSource::Forwarded(Some(TurnOrigin::Schedule {
                task_id: record.run.task_id.clone(),
                run_id: run_id.clone(),
            })),
        ))
        .await
        .map_err(|e| e.message)?;
        state.schedules.store.update_run(run_id, |r, _| {
            r.run.turn_id = Some(turn.clone());
            r.run.status = ScheduledRunStatus::Running;
            r.run.started_at_unix_ms = Some(now());
            let actual = |key: &str| {
                snapshot
                    .config_options
                    .iter()
                    .find(|o| o.id == key)
                    .and_then(current)
                    .filter(|value| value.len() <= 4096)
                    .map(str::to_owned)
            };
            r.run.effective_selection = Some(ScheduledSelection {
                model: actual("model"),
                reasoning_effort: actual("reasoning_effort"),
                permission_mode: actual("permission_mode"),
                skill_id: record.definition.selection.skill_id.clone(),
            });
            Ok(())
        })?;
        turn
    };
    notify(state, &record.run.task_id, None).await;
    let mut observation = Observation::new();
    loop {
        tokio::select! {
            event=tap.recv()=>{
                let Some(event)=event else{return Err("Scheduled conversation event stream closed".into())};
                if event.turn_id.as_ref()!=Some(&turn){continue}
                if observation.observe(&event){break}
            }
            _=tokio::time::sleep(Duration::from_millis(250))=>{
                if state.schedules.stopping.load(Ordering::Acquire){return Err("Service stopped while this run was active".into())}
                let snapshot=session.snapshot().await;
                if matches!(snapshot.runtime,SessionRuntimeState::Exited|SessionRuntimeState::ProtocolError){return Err("Scheduled conversation process ended without a terminal turn outcome".into())}
            }
        }
    }
    let counts = match (baseline, session.reported_turn_tokens(&turn).await) {
        (Some(before), Some(after)) => difference(&before, &after),
        _ => None,
    };
    finish(state, run_id, observation, counts)?;
    Ok(())
}

async fn cancel_before_start(state: &ServerState, record: &RunRecord) -> Result<(), String> {
    state.schedules.store.update_run(&record.run.id, |r, _| {
        r.run.detail = Some("Stopped before native admission".into());
        if r.restore_options.is_some() {
            r.run.status = ScheduledRunStatus::Restoring;
            r.terminal_status = Some(ScheduledRunStatus::Cancelled);
        } else {
            r.run.status = ScheduledRunStatus::Cancelled;
            r.run.ended_at_unix_ms = Some(now());
        }
        Ok(())
    })?;
    Ok(())
}

async fn cancel_and_notify(state: &ServerState, record: &RunRecord) -> Result<(), String> {
    cancel_before_start(state, record).await?;
    let saved = state.schedules.store.get_run(&record.run.id)?;
    notify(state, &saved.run.task_id, Some(&saved.run)).await;
    Ok(())
}

pub(super) async fn stop_active(
    state: &ServerState,
    task: &str,
    only: Option<&str>,
) -> Result<(), String> {
    for record in state.schedules.store.active_runs(Some(task))? {
        if !record.run.status.is_active() || only.is_some_and(|id| id != record.run.id) {
            continue;
        }
        let record = state.schedules.store.update_run(&record.run.id, |r, _| {
            r.stop_requested = true;
            Ok(())
        })?;
        if let (Some(id), Some(turn)) = (record.run.session_id, record.run.turn_id) {
            let session = state.sessions.lock().await.get(&id).cloned();
            if let Some(session) = session {
                session.cancel_turn(&turn).await?;
            }
        }
    }
    Ok(())
}

fn relevant(event: &SessionEvent) -> bool {
    matches!(
        event.event,
        SessionEventKind::TurnStarted { .. }
            | SessionEventKind::TurnCompleted { .. }
            | SessionEventKind::TurnTiming { .. }
            | SessionEventKind::AgentMessageChunk { .. }
            | SessionEventKind::AgentMessageSnapshot { .. }
            | SessionEventKind::ToolCall { .. }
            | SessionEventKind::TurnDiffUpdated { .. }
    )
}
struct Observation {
    digest: Context,
    reply: String,
    tools: HashSet<ToolCallId>,
    changed_files: bool,
    status: ScheduledRunStatus,
    detail: Option<String>,
    elapsed: Option<u64>,
}
impl Observation {
    fn new() -> Self {
        Self {
            digest: Context::new(&SHA256),
            reply: String::new(),
            tools: HashSet::new(),
            changed_files: false,
            status: ScheduledRunStatus::Interrupted,
            detail: None,
            elapsed: None,
        }
    }
    fn observe(&mut self, event: &SessionEvent) -> bool {
        match &event.event {
            SessionEventKind::AgentMessageSnapshot { text } => {
                self.digest = Context::new(&SHA256);
                self.reply.clear();
                self.text(text);
            }
            SessionEventKind::AgentMessageChunk { text } => self.text(text),
            SessionEventKind::ToolCall {
                tool_call_id, kind, ..
            } => {
                if self.tools.len() < 100_000 {
                    self.tools.insert(tool_call_id.clone());
                }
                if matches!(kind, Some(ToolKind::Edit)) {
                    self.changed_files = true;
                }
            }
            SessionEventKind::TurnDiffUpdated { diff: Some(diff) }
                if !diff.text.trim().is_empty() =>
            {
                self.changed_files = true
            }
            SessionEventKind::TurnTiming {
                elapsed_ms: Some(elapsed),
                ..
            } => self.elapsed = Some(*elapsed),
            SessionEventKind::TurnCompleted {
                status,
                stop_reason,
            } => {
                self.status = match status {
                    TurnStatus::Completed => ScheduledRunStatus::Completed,
                    TurnStatus::Cancelled => ScheduledRunStatus::Cancelled,
                    _ => ScheduledRunStatus::Failed,
                };
                self.detail = Some(crate::tool_text::head_and_tail(stop_reason, 2048).text);
                return true;
            }
            _ => {}
        }
        false
    }
    fn text(&mut self, text: &str) {
        self.digest.update(text.as_bytes());
        let remaining = 8192usize.saturating_sub(self.reply.len());
        if remaining > 0 {
            self.reply
                .push_str(&crate::tool_text::head_and_tail(text, remaining).text);
        }
    }
}
fn finish(
    state: &ServerState,
    id: &str,
    observation: Observation,
    counts: Option<UsageCounts>,
) -> Result<(), String> {
    let digest = observation
        .digest
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    state.schedules.store.update_run(id, |record, owner| {
        if record.restore_options.is_some() {
            record.run.status=ScheduledRunStatus::Restoring;
            record.terminal_status=Some(observation.status);
        } else { record.run.status=observation.status;record.run.ended_at_unix_ms=Some(now()); }
        record.run.detail=observation.detail;record.run.reply_preview=observation.reply;
        record.run.output_changed=Some(observation.changed_files || owner.last_output_digest.as_ref()!=Some(&digest));
        record.run.usage=ScheduledRunUsage {
            elapsed_ms:observation.elapsed,observed_tool_calls:observation.tools.len() as u32,
            unavailable_reason:counts.is_none().then(||"No comparable native counters were reported for this turn; context occupancy, account allowance and estimated billing are not run usage".into()),tokens:counts
        };
        record.output_digest=Some(digest.clone());
        if record.run.status==ScheduledRunStatus::Completed { owner.last_output_digest=Some(digest); }
        Ok(())
    })?;
    Ok(())
}
fn difference(before: &UsageCounts, after: &UsageCounts) -> Option<UsageCounts> {
    fn delta(before: Option<u64>, after: Option<u64>) -> Option<u64> {
        after?.checked_sub(before?)
    }
    Some(UsageCounts {
        tokens: after.tokens.checked_sub(before.tokens)?,
        input: delta(before.input, after.input),
        cached: delta(before.cached, after.cached),
        cache_writes: delta(before.cache_writes, after.cache_writes),
        output: delta(before.output, after.output),
        reasoning: delta(before.reasoning, after.reasoning),
    })
}

pub(super) async fn recover(state: &Arc<ServerState>) -> Result<(), String> {
    for mut record in state.schedules.store.unsettled()? {
        let mut observation = Observation::new();
        let mut turn = record.run.turn_id.clone();
        if let Some(id) = &record.run.session_id {
            crate::event_journal::EventJournal::with_passive_history(
                &state.schedules.root,
                id,
                |history| {
                    history.visit(1, history.last_seq, |e| {
                        if let SessionEventKind::TurnStarted {
                            origin: Some(TurnOrigin::Schedule { run_id, .. }),
                            ..
                        } = &e.event
                            && run_id == &record.run.id
                        {
                            turn = e.turn_id.clone();
                        }
                        if turn.is_some() && e.turn_id == turn {
                            observation.observe(e);
                        }
                        true
                    })
                },
            )
            .map_err(|e| e.to_string())?;
            record.run.turn_id = turn;
            if let Some(options) = record.restore_options.take() {
                restore_offline(state, id, options).await?;
            }
        }
        if record.run.status.is_active() {
            let saved_terminal = record.terminal_status.take();
            record.run.status = saved_terminal.unwrap_or(observation.status);
            if saved_terminal.is_none() {
                record.run.reply_preview = observation.reply;
                record.run.usage.elapsed_ms = observation.elapsed;
                record.run.usage.observed_tool_calls = observation.tools.len() as u32;
                record.run.detail=observation.detail.or_else(||Some("Service stopped before a retained native completion; this run was not replayed".into()));
            }
            if record.run.usage.tokens.is_none() {
                record.run.usage.unavailable_reason =
                    Some("Service restarted before run usage was saved".into());
            }
            record.run.ended_at_unix_ms = Some(now());
        }
        record.terminal_status = None;
        let saved = state
            .schedules
            .store
            .update_run(&record.run.id.clone(), |r, _| {
                *r = record;
                Ok(())
            })?;
        notify(state, &saved.run.task_id, Some(&saved.run)).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn spend_is_a_checked_native_delta_and_unknown_parts_stay_absent() {
        let before = UsageCounts {
            tokens: 100,
            input: Some(90),
            output: Some(10),
            ..UsageCounts::default()
        };
        let after = UsageCounts {
            tokens: 140,
            input: Some(120),
            output: Some(20),
            ..UsageCounts::default()
        };
        let d = difference(&before, &after).unwrap();
        assert_eq!(d.tokens, 40);
        assert_eq!(d.input, Some(30));
        assert_eq!(d.cached, None);
        assert!(difference(&after, &before).is_none());
    }
}
