//! Service-owned wall-clock scheduling, with durable claims and exact identity.
mod runtime;
mod store;
mod timing;

use crate::ServerState;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc, Mutex as StdMutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use synchord_protocol::*;
use tokio::sync::Mutex;

pub(crate) struct Schedules {
    store: store::Store,
    root: PathBuf,
    startup_cutoff: u64,
    startup_tasks: StdMutex<HashSet<String>>,
    stopping: AtomicBool,
    leases: StdMutex<HashMap<SessionId, String>>,
    restore_blocked: StdMutex<HashSet<SessionId>>,
    recovery_error: StdMutex<Option<String>>,
    last_error: StdMutex<Option<String>>,
    spawned: StdMutex<HashSet<String>>,
    admission: Mutex<()>,
    workers: Mutex<tokio::task::JoinSet<()>>,
    permits: Arc<tokio::sync::Semaphore>,
}
pub(super) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
type Answer = Result<Value, (i32, String)>;
fn invalid(e: impl ToString) -> (i32, String) {
    (-32602, e.to_string())
}
fn failure(e: impl ToString) -> (i32, String) {
    (-32044, e.to_string())
}
fn parse<T: DeserializeOwned>(params: Value) -> Result<T, (i32, String)> {
    serde_json::from_value(params).map_err(invalid)
}
fn value(v: impl Serialize) -> Answer {
    serde_json::to_value(v).map_err(failure)
}
fn uuid(id: &str) -> Result<(), (i32, String)> {
    uuid::Uuid::parse_str(id)
        .map(|_| ())
        .map_err(|_| invalid("Expected an opaque UUID"))
}

impl Schedules {
    pub(crate) fn open(root: &std::path::Path) -> Self {
        let store = store::Store::open(root);
        let startup_tasks = store
            .all()
            .unwrap_or_default()
            .into_iter()
            .map(|r| r.task.id)
            .collect();
        Self {
            store,
            startup_tasks: StdMutex::new(startup_tasks),
            root: root.into(),
            startup_cutoff: now(),
            stopping: AtomicBool::new(false),
            leases: StdMutex::new(HashMap::new()),
            restore_blocked: StdMutex::new(HashSet::new()),
            recovery_error: StdMutex::new(None),
            last_error: StdMutex::new(None),
            spawned: StdMutex::new(HashSet::new()),
            admission: Mutex::new(()),
            workers: Mutex::new(tokio::task::JoinSet::new()),
            permits: Arc::new(tokio::sync::Semaphore::new(4)),
        }
    }
    pub(crate) fn owner(&self, id: &SessionId) -> Option<String> {
        self.leases
            .lock()
            .expect("schedule lease lock")
            .get(id)
            .cloned()
    }
    pub(crate) fn open_refusal(&self, id: &SessionId) -> Option<String> {
        if let Some(error) = self
            .recovery_error
            .lock()
            .expect("schedule recovery lock")
            .as_ref()
        {
            return Some(format!(
                "Scheduled configuration recovery failed: {error}; repair the scheduler store and restart before resuming saved conversations"
            ));
        }
        self.restore_blocked.lock().expect("schedule restore lock").contains(id).then(||"Scheduled settings could not be restored; this process was closed. Restart the service to recover its saved settings before resuming".into())
    }
}

pub(crate) async fn start(state: &Arc<ServerState>) {
    if let Err(e) = runtime::recover(state).await {
        eprintln!("agentd scheduler recovery failed: {e}");
        report_error(state, None, &e).await;
        *state
            .schedules
            .recovery_error
            .lock()
            .expect("schedule recovery lock") = Some(e);
        state.schedules.stopping.store(true, Ordering::Release);
        return;
    }
    // No overdue occurrence from a stopped service is run in a new process.
    tick(state).await;
    let weak = Arc::downgrade(state);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let Some(state) = weak.upgrade() else { return };
            if state.schedules.stopping.load(Ordering::Acquire) {
                return;
            }
            tick(&state).await;
        }
    });
}

async fn tick(state: &Arc<ServerState>) {
    if state.schedules.stopping.load(Ordering::Acquire) {
        return;
    }
    let (tasks, outside) = match state.schedules.store.listed() {
        Ok(listed) => listed,
        Err(error) => {
            report_error(state, None, &error).await;
            return;
        }
    };
    let mut healthy = outside.is_empty();
    if let Some(id) = outside.first() {
        // Said once, as long as it lasts; what the person saved still runs.
        report_error(state, Some(id), store::CHANGED_OUTSIDE).await;
    }
    for record in tasks {
        let startup_cutoff = if state
            .schedules
            .startup_tasks
            .lock()
            .expect("schedule startup lock")
            .contains(&record.task.id)
        {
            state.schedules.startup_cutoff
        } else {
            0
        };
        match state
            .schedules
            .store
            .claim(&record.task.id, now(), startup_cutoff)
        {
            Ok(Some(run)) => {
                state
                    .schedules
                    .startup_tasks
                    .lock()
                    .expect("schedule startup lock")
                    .remove(&record.task.id);
                notify(state, &record.task.id, Some(&run.run)).await;
                spawn(state, run).await;
            }
            Ok(None) => {}
            Err(error) => {
                healthy = false;
                report_error(state, Some(&record.task.id), &error).await;
            }
        }
    }
    if healthy {
        *state
            .schedules
            .last_error
            .lock()
            .expect("schedule error lock") = None;
    }
    let mut workers = state.schedules.workers.lock().await;
    while let Some(result) = workers.try_join_next() {
        if let Err(e) = result {
            eprintln!("agentd scheduler worker failed: {e}");
        }
    }
}

async fn spawn(state: &Arc<ServerState>, record: store::RunRecord) {
    if !record.run.status.is_active()
        || !state
            .schedules
            .spawned
            .lock()
            .expect("schedule spawn lock")
            .insert(record.run.id.clone())
    {
        return;
    }
    let state = state.clone();
    let workers = state.clone();
    workers.schedules.workers.lock().await.spawn(async move {
        let id = record.run.id.clone();
        let _permit = state.schedules.permits.clone().acquire_owned().await;
        if let Err(e) = runtime::execute(&state, record).await {
            let ended = state.schedules.store.update_run(&id, |record, _| {
                if record.run.status.is_active() {
                    record.run.status = ScheduledRunStatus::Failed;
                    record.run.detail = Some(e.clone());
                    record.run.ended_at_unix_ms = Some(now());
                }
                Ok(())
            });
            if let Ok(record) = ended {
                notify(&state, &record.run.task_id, Some(&record.run)).await;
            } else {
                eprintln!("agentd scheduler could not persist a failed run: {e}");
                report_error(&state, None, &e).await;
            }
        }
        if state
            .schedules
            .store
            .get_run(&id)
            .is_ok_and(|r| !r.run.status.is_active() && r.restore_options.is_none())
        {
            state
                .schedules
                .spawned
                .lock()
                .expect("schedule spawn lock")
                .remove(&id);
        }
    });
}

async fn report_error(state: &ServerState, id: Option<&str>, message: &str) {
    let message = crate::tool_text::head_and_tail(message, 2048).text;
    let key = message.clone();
    {
        let mut last = state
            .schedules
            .last_error
            .lock()
            .expect("schedule error lock");
        if last.as_ref() == Some(&key) {
            return;
        }
        *last = Some(key);
    }
    let _ = state
        .desktop
        .notify(
            "schedule.error",
            serde_json::json!(ScheduledTaskErrorNotification {
                task_id: id.map(str::to_owned),
                message
            }),
        )
        .await;
}

async fn notify(state: &ServerState, id: &str, attention: Option<&ScheduledRun>) {
    if let Ok(record) = state.schedules.store.get(id) {
        let _ = state
            .desktop
            .notify(
                "schedule.changed",
                serde_json::json!(ScheduledTaskChangedNotification {
                    task_id: id.into(),
                    revision: record.task.revision
                }),
            )
            .await;
    }
    if let Some(run) = attention.filter(|r| {
        !r.status.is_active()
            && (r.status != ScheduledRunStatus::Completed || r.output_changed != Some(false))
    }) {
        let _ = state
            .desktop
            .notify(
                "schedule.attention",
                serde_json::json!(ScheduledTaskAttentionNotification {
                    task_id: id.into(),
                    run_id: run.id.clone(),
                    status: run.status,
                    session_id: run.session_id.clone()
                }),
            )
            .await;
    }
}

async fn validate(
    state: &ServerState,
    definition: &ScheduledTaskDefinition,
) -> Result<(), (i32, String)> {
    if definition.name.trim().is_empty()
        || definition.name.len() > 256
        || definition.name.contains(['\n', '\r', '\0'])
    {
        return Err(invalid("Task name requires 1–256 bytes on one line"));
    }
    if definition.prompt.trim().is_empty()
        || definition.prompt.len() > 32 * 1024
        || definition.prompt.contains('\0')
    {
        return Err(invalid(
            "Scheduled prompt requires 1–32,768 bytes without NUL",
        ));
    }
    if crate::session::slash_command_name(&definition.prompt).is_some() {
        return Err(invalid(
            "Schedule a prompt, rather than a native slash command",
        ));
    }
    timing::validate(&definition.timing).map_err(invalid)?;
    for text in [
        &definition.selection.model,
        &definition.selection.reasoning_effort,
        &definition.selection.permission_mode,
        &definition.selection.skill_id,
    ]
    .into_iter()
    .flatten()
    {
        if text.trim().is_empty() || text.len() > 4096 || text.contains('\0') {
            return Err(invalid(
                "Invalid scheduled model, effort, permission or skill selection",
            ));
        }
    }
    match &definition.destination {
        ScheduledDestination::SameSession { session_id } => {
            let store = state.durable_store.lock().await;
            let session = store
                .session(session_id)
                .ok_or_else(|| invalid("Scheduled conversation not found"))?;
            if let Some(reason) = crate::session::retired_transport_reason(
                session.agent,
                session.effective_transport(),
            ) {
                return Err(invalid(reason));
            }
            if crate::runs::readonly::contains(store.root(), session_id)
                || state.runs.owns_active(session_id)
            {
                return Err(invalid(
                    "An evaluator or active collaboration conversation cannot own a schedule",
                ));
            }
        }
        ScheduledDestination::NewSession {
            workspace_path,
            agent,
            transport,
            worktree,
        } => {
            crate::session::resolve_transport(*agent, Some(*transport)).map_err(invalid)?;
            if !std::path::Path::new(workspace_path.as_str()).is_dir() {
                return Err(invalid("Scheduled workspace does not exist"));
            }
            if *worktree {
                crate::worktree::repository_state(workspace_path)
                    .await
                    .map_err(invalid)?;
            }
        }
    }
    Ok(())
}

/// A Claude Code `/loop` becomes a same-conversation interval task here,
/// through the same validation and store as `schedule.create`, so its
/// runs, stop and ledger are the scheduler's own. The elapsed interval
/// keeps its anchor; `UTC` is retained for presentation only.
pub(crate) async fn create_loop_task(
    state: &ServerState,
    session_id: &SessionId,
    every_seconds: u32,
    prompt: String,
) -> Result<ScheduledTask, String> {
    let name = {
        let head: String = prompt
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .take(120)
            .collect();
        let name = format!("Loop: {head}");
        name.chars().take(200).collect::<String>()
    };
    let definition = ScheduledTaskDefinition {
        name,
        prompt,
        timing: ScheduledTiming {
            time_zone: "UTC".to_owned(),
            recurrence: ScheduledRecurrence::Interval {
                anchor_unix_ms: now(),
                every_seconds,
            },
        },
        destination: ScheduledDestination::SameSession {
            session_id: session_id.clone(),
        },
        selection: ScheduledSelection::default(),
    };
    validate(state, &definition)
        .await
        .map_err(|(_, message)| message)?;
    let record = state
        .schedules
        .store
        .create(&uuid::Uuid::new_v4().to_string(), definition, false)
        .map_err(|error| error.to_string())?;
    notify(state, &record.task.id, None).await;
    Ok(record.task)
}

async fn handle(state: &Arc<ServerState>, method: &str, params: Value) -> Answer {
    if state.schedules.stopping.load(Ordering::Acquire) {
        return Err(failure("Scheduler is stopped or recovery is unavailable"));
    }
    match method {
        "schedule.list" => {
            let p: ListScheduledTasksParams = parse(params)?;
            let tasks:Vec<ScheduledTask>=state.schedules.store.all().map_err(failure)?.into_iter().map(|r|r.task).filter(|t|p.include_deleted||!t.deleted).filter(|t|p.session_id.as_ref().is_none_or(|id|matches!(&t.definition.destination,ScheduledDestination::SameSession{session_id} if session_id==id))).collect();
            let active_runs = state
                .schedules
                .store
                .active_runs(None)
                .map_err(failure)?
                .into_iter()
                .map(|r| r.run)
                .filter(|r| tasks.iter().any(|task| task.id == r.task_id))
                .collect();
            value(ListScheduledTasksResponse { tasks, active_runs })
        }
        "schedule.get" => {
            let p: ScheduledTaskParams = parse(params)?;
            let task = state.schedules.store.get(&p.task_id).map_err(failure)?.task;
            let run = state
                .schedules
                .store
                .active_runs(Some(&p.task_id))
                .map_err(failure)?
                .into_iter()
                .next()
                .map(|r| r.run);
            value(ScheduledTaskResponse { task, run })
        }
        "schedule.runs" => {
            let p: ListScheduledRunsParams = parse(params)?;
            let limit = p.limit.unwrap_or(20);
            if limit == 0 || limit > 100 || p.before_sequence.is_some_and(|n| n > i64::MAX as u64) {
                return Err(invalid(
                    "Run page limit is 1–100 and its cursor must be a valid sequence",
                ));
            }
            state.schedules.store.get(&p.task_id).map_err(failure)?;
            let mut runs = state
                .schedules
                .store
                .runs(&p.task_id, p.before_sequence, limit + 1)
                .map_err(failure)?
                .into_iter()
                .map(|r| r.run)
                .collect::<Vec<_>>();
            let available = runs.len();
            let mut bytes = 0usize;
            let count = runs
                .iter()
                .take(limit as usize)
                .take_while(|run| {
                    bytes = bytes.saturating_add(
                        serde_json::to_vec(run).map_or(usize::MAX, |value| value.len() + 1),
                    );
                    bytes <= 512 * 1024
                })
                .count();
            if count == 0 && available > 0 {
                return Err(failure("A scheduled run exceeds the response size limit"));
            }
            let more = available > count;
            runs.truncate(count);
            let next_before_sequence = if more {
                runs.last().map(|r| r.sequence)
            } else {
                None
            };
            value(ListScheduledRunsResponse {
                runs,
                next_before_sequence,
            })
        }
        "schedule.create" => {
            let p: CreateScheduledTaskParams = parse(params)?;
            uuid(&p.request_id)?;
            validate(state, &p.definition).await?;
            let record = state
                .schedules
                .store
                .create(&p.request_id, p.definition, p.paused)
                .map_err(failure)?;
            notify(state, &record.task.id, None).await;
            value(ScheduledTaskResponse {
                task: record.task,
                run: None,
            })
        }
        "schedule.update" => {
            let p: UpdateScheduledTaskParams = parse(params)?;
            validate(state, &p.definition).await?;
            let record = state
                .schedules
                .store
                .change(&p.task_id, p.revision, |record, busy| {
                    if busy {
                        return Err("Stop the active run before editing its schedule".into());
                    }
                    let next = if record.task.paused {
                        None
                    } else {
                        timing::next(&p.definition.timing, now())?
                    };
                    if !record.task.paused && next.is_none() {
                        return Err("Choose a future scheduled instant".into());
                    }
                    record.task.definition = p.definition;
                    record.task.next_run_at_unix_ms = next;
                    Ok(())
                })
                .map_err(failure)?;
            state
                .schedules
                .startup_tasks
                .lock()
                .expect("schedule startup lock")
                .remove(&p.task_id);
            notify(state, &p.task_id, None).await;
            value(ScheduledTaskResponse {
                task: record.task,
                run: None,
            })
        }
        "schedule.pause" | "schedule.resume" | "schedule.delete" => {
            let p: ControlScheduledTaskParams = parse(params)?;
            let _admission = state.schedules.admission.lock().await;
            let record = state
                .schedules
                .store
                .change(&p.task_id, p.revision, |record, _| {
                    record.task.paused = method != "schedule.resume";
                    record.task.deleted = method == "schedule.delete";
                    record.task.next_run_at_unix_ms = if record.task.paused {
                        None
                    } else {
                        timing::next(&record.task.definition.timing, now())?
                    };
                    if !record.task.paused && record.task.next_run_at_unix_ms.is_none() {
                        return Err(
                            "The one-time trigger has passed; edit its time or use Run now".into(),
                        );
                    }
                    Ok(())
                })
                .map_err(failure)?;
            state
                .schedules
                .startup_tasks
                .lock()
                .expect("schedule startup lock")
                .remove(&p.task_id);
            if method == "schedule.delete" {
                runtime::stop_active(state, &p.task_id, None)
                    .await
                    .map_err(failure)?;
            }
            notify(state, &p.task_id, None).await;
            value(ScheduledTaskResponse {
                task: state
                    .schedules
                    .store
                    .get(&record.task.id)
                    .map_err(failure)?
                    .task,
                run: None,
            })
        }
        "schedule.runNow" => {
            let p: RunScheduledTaskParams = parse(params)?;
            uuid(&p.request_id)?;
            let record = state
                .schedules
                .store
                .manual(&p.task_id, p.revision, &p.request_id)
                .map_err(failure)?;
            let run = record.run.clone();
            spawn(state, record).await;
            notify(state, &p.task_id, None).await;
            value(ScheduledTaskResponse {
                task: state.schedules.store.get(&p.task_id).map_err(failure)?.task,
                run: Some(run),
            })
        }
        "schedule.stop" => {
            let p: StopScheduledTaskParams = parse(params)?;
            let _admission = state.schedules.admission.lock().await;
            let run = state.schedules.store.get_run(&p.run_id).map_err(failure)?;
            if run.run.task_id != p.task_id || !run.run.status.is_active() {
                return Err(failure(
                    "The named run is no longer active in this scheduled task",
                ));
            }
            state
                .schedules
                .store
                .change(&p.task_id, p.revision, |record, _| {
                    record.task.paused = true;
                    record.task.next_run_at_unix_ms = None;
                    Ok(())
                })
                .map_err(failure)?;
            runtime::stop_active(state, &p.task_id, Some(&p.run_id))
                .await
                .map_err(failure)?;
            notify(state, &p.task_id, None).await;
            value(ScheduledTaskResponse {
                task: state.schedules.store.get(&p.task_id).map_err(failure)?.task,
                run: Some(
                    state
                        .schedules
                        .store
                        .get_run(&p.run_id)
                        .map_err(failure)?
                        .run,
                ),
            })
        }
        _ => Err((-32601, "Unknown schedule method".into())),
    }
}

pub(crate) async fn handle_request(
    client: &RpcClient,
    state: &Arc<ServerState>,
    request: RpcRequest,
) -> crate::RequestOutcome {
    match handle(state, &request.method, request.params).await {
        Ok(v) => client.respond_success(request.id, v).await?,
        Err((code, e)) => client.respond_error(request.id, code, e).await?,
    }
    Ok(true)
}

pub(crate) async fn shutdown(state: &ServerState) {
    state.schedules.stopping.store(true, Ordering::Release);
    let mut workers = state.schedules.workers.lock().await;
    workers.abort_all();
    while workers.join_next().await.is_some() {}
}
