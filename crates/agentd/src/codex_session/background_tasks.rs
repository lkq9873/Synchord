//! Loaded-thread unified-exec processes, observed independently of user turns.
//! Process ids are app-server handles, never OS pids. Public task ids belong to
//! this adapter instance, so saved history cannot control a replacement process.

use super::CodexSession;
use crate::tool_text::truncate_line;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use synchord_protocol::{
    AgentPath, BackgroundTaskReference, RpcTransportError, SessionEventKind, SessionTask,
    SessionTasks, ToolCallId, TurnId,
};
use tokio::sync::{Mutex, Notify};
use tokio::time::{sleep, timeout};

const MAX_LIVE: usize = 128;
const HISTORY: usize = 32;
const CALL_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct Key {
    item: String,
    process: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Terminal {
    item_id: String,
    process_id: String,
    command: String,
    cwd: String,
}

impl Terminal {
    fn key(&self) -> Key {
        Key {
            item: self.item_id.clone(),
            process: self.process_id.clone(),
        }
    }
    fn validate(&self) -> Result<(), String> {
        if self.item_id.is_empty()
            || self.item_id.len() > 512
            || self.process_id.is_empty()
            || self.process_id.len() > 512
            || self.cwd.len() > 4096
            || ToolCallId::parse(self.item_id.clone()).is_err()
            || AgentPath::new(self.cwd.clone()).is_err()
        {
            return Err(
                "Codex returned an invalid background terminal identity or directory".into(),
            );
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    data: Vec<Terminal>,
    next_cursor: Option<String>,
}

struct Entry {
    task: SessionTask,
    native_turn: Option<String>,
    visible: bool,
    completed: bool,
}

#[derive(Default)]
struct State {
    entries: HashMap<Key, Entry>,
    view: SessionTasks,
    revision: u64,
    disabled: bool,
    closed: bool,
}

#[derive(Default)]
pub(super) struct BackgroundTasks {
    state: Mutex<State>,
    /// Serializes full list reads and stop decisions, never the stdout reader.
    refresh: Mutex<()>,
    wake: Notify,
}

impl State {
    fn entry(&mut self, row: &Terminal) -> &mut Entry {
        self.entries.entry(row.key()).or_insert_with(|| Entry {
            task: SessionTask {
                model: None,
                reasoning_effort: None,
                id: uuid::Uuid::new_v4().to_string(),
                description: truncate_line(&row.command, 512),
                kind: None,
                workflow_name: None,
                tool_call_id: ToolCallId::parse(row.item_id.clone()).ok(),
                origin_turn_id: None,
                status: None,
                backgrounded: None,
                ambient: false,
                summary: None,
                report: None,
                output_file: None,
                cwd: AgentPath::new(row.cwd.clone()).ok(),
                exit_code: None,
                duration_ms: None,
                usage: None,
                error: None,
                accepts_messages: false,
                retryable: false,
                resumable: false,
                pausable: false,
                closable: false,
            },
            native_turn: None,
            visible: false,
            completed: false,
        })
    }

    fn remember(&mut self, task: SessionTask) {
        if let Some(old) = self.view.items.iter_mut().find(|old| old.id == task.id) {
            *old = task;
        } else {
            self.view.items.push(task);
        }
    }

    fn prune(&mut self) {
        let live: HashSet<_> = self
            .view
            .live_background
            .iter()
            .map(|task| task.id.as_str())
            .collect();
        let history: HashSet<_> = self
            .view
            .items
            .iter()
            .rev()
            .filter(|task| !live.contains(task.id.as_str()))
            .take(HISTORY)
            .map(|task| task.id.clone())
            .collect();
        self.view
            .items
            .retain(|task| live.contains(task.id.as_str()) || history.contains(&task.id));
        self.entries.retain(|_, entry| {
            (!entry.visible && !entry.completed)
                || live.contains(entry.task.id.as_str())
                || history.contains(&entry.task.id)
        });
    }

    fn replace(&mut self, rows: Vec<Terminal>, revision: u64) -> bool {
        // A notification delivered while this paginated read was in flight is
        // newer evidence. Never resurrect its completed process from that read.
        if self.closed || revision != self.revision {
            return false;
        }
        let mut live = Vec::new();
        for row in rows {
            let entry = self.entry(&row);
            if entry.completed {
                continue;
            }
            entry.visible = true;
            entry.task.backgrounded = Some(true);
            entry.task.description = truncate_line(&row.command, 512);
            entry.task.cwd = AgentPath::new(row.cwd).ok();
            let task = entry.task.clone();
            live.push(BackgroundTaskReference {
                id: task.id.clone(),
                description: task.description.clone(),
                ambient: false,
            });
            self.remember(task);
        }
        self.view.live_background = live;
        self.view.observing = true;
        self.view.observation_error = None;
        self.prune();
        true
    }

    fn owned(&self, id: &str) -> Option<Key> {
        if self.closed
            || !self.view.observing
            || !self.view.live_background.iter().any(|task| task.id == id)
        {
            return None;
        }
        self.entries
            .iter()
            .find(|(_, entry)| entry.task.id == id && !entry.completed)
            .map(|(key, _)| key.clone())
    }
}

impl BackgroundTasks {
    pub(super) async fn restore(&self, tasks: Option<SessionTasks>) {
        let mut state = self.state.lock().await;
        state.view = tasks.unwrap_or_default();
        state.view.observing = false;
        state.view.live_background.clear();
        state.view.observation_error = None;
    }

    pub(super) fn wake(&self) {
        self.wake.notify_one();
    }

    pub(super) async fn close(&self, session: &CodexSession) {
        let mut state = self.state.lock().await;
        let previous = state.view.clone();
        state.closed = true;
        state.revision += 1;
        state.entries.clear();
        state.view.observing = false;
        state.view.live_background.clear();
        publish(session, &state, previous).await;
        self.wake();
    }

    pub(super) async fn item(
        &self,
        session: &CodexSession,
        item: &Value,
        native_turn: Option<&str>,
        origin: Option<TurnId>,
        completed: bool,
        current: bool,
    ) {
        if item.get("type").and_then(Value::as_str) != Some("commandExecution") {
            return;
        }
        let (Some(id), Some(process), Some(native_turn)) = (
            item.get("id").and_then(Value::as_str),
            item.get("processId").and_then(Value::as_str),
            native_turn,
        ) else {
            return;
        };
        let row = Terminal {
            item_id: id.into(),
            process_id: process.into(),
            command: item
                .get("command")
                .and_then(Value::as_str)
                .unwrap_or("Command")
                .into(),
            cwd: item.get("cwd").and_then(Value::as_str).unwrap_or("").into(),
        };
        if row.validate().is_err() {
            return;
        }
        let mut state = self.state.lock().await;
        if state.closed {
            return;
        }
        let previous = state.view.clone();
        let key = row.key();
        if !completed && current {
            let entry = state.entry(&row);
            if entry.completed {
                return;
            }
            entry.native_turn = Some(native_turn.into());
            entry.task.origin_turn_id = origin;
        }
        let Some(entry) = state.entries.get_mut(&key) else {
            return;
        };
        if entry
            .native_turn
            .as_deref()
            .is_some_and(|turn| turn != native_turn)
            || entry.completed
        {
            return;
        }
        if let Some(status) = item.get("status").and_then(Value::as_str) {
            entry.task.status = Some(truncate_line(status, 128));
        }
        if completed {
            entry.completed = true;
            // Keep late completions even when a brief task fell between polls.
            entry.visible |= !current;
            entry.task.summary = item
                .get("aggregatedOutput")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
                .map(|text| truncate_line(text, 2048));
            entry.task.exit_code = item
                .get("exitCode")
                .and_then(Value::as_i64)
                .and_then(|n| i32::try_from(n).ok());
            entry.task.duration_ms = item.get("durationMs").and_then(Value::as_u64);
        }
        let task = entry.visible.then(|| entry.task.clone());
        let task_id = entry.task.id.clone();
        if completed {
            state.view.live_background.retain(|task| task.id != task_id);
        }
        if let Some(task) = task {
            state.remember(task);
        } else if completed {
            state.entries.remove(&key);
        }
        state.revision += 1;
        state.prune();
        publish(session, &state, previous).await;
        self.wake();
    }
}

async fn publish(session: &CodexSession, state: &State, previous: SessionTasks) {
    if state.view != previous {
        // Hold the state lock through journal delivery: concurrent polling and
        // item notifications must not publish older snapshots after newer ones.
        session
            .emit(
                None,
                SessionEventKind::TasksChanged {
                    tasks: state.view.clone(),
                },
            )
            .await;
    }
}

async fn list(session: &CodexSession) -> Result<Vec<Terminal>, (String, bool)> {
    let mut rows = Vec::new();
    let mut cursor = None;
    let mut cursors = HashSet::new();
    let mut keys = HashSet::new();
    let mut processes = HashSet::new();
    for _ in 0..MAX_LIVE {
        let reply = timeout(CALL_TIMEOUT, session.rpc.call("thread/backgroundTerminals/list",
            json!({"threadId":session.native_thread_id.as_ref(),"cursor":cursor,"limit":MAX_LIVE}))).await
            .map_err(|_| ("Codex background terminal list timed out".into(), false))?
            .map_err(|error| {
                let unsupported = matches!(error, RpcTransportError::Remote { code: synchord_protocol::METHOD_NOT_FOUND, .. });
                (format!("Codex background terminal observation failed: {error}"), unsupported)
            })?;
        let page: Page = serde_json::from_value(reply).map_err(|error| {
            (
                format!("Invalid Codex background terminal list: {error}"),
                false,
            )
        })?;
        for row in page.data {
            row.validate().map_err(|error| (error, false))?;
            if rows.len() >= MAX_LIVE
                || !keys.insert(row.key())
                || !processes.insert(row.process_id.clone())
            {
                return Err((
                    "Codex background terminal list exceeded its limit or repeated an item".into(),
                    false,
                ));
            }
            rows.push(row);
        }
        match page.next_cursor {
            None => return Ok(rows),
            Some(next)
                if !next.is_empty() && next.len() <= 4096 && cursors.insert(next.clone()) =>
            {
                cursor = Some(next)
            }
            _ => {
                return Err((
                    "Codex background terminal list repeated an invalid cursor".into(),
                    false,
                ));
            }
        }
    }
    Err((
        "Codex background terminal list exceeded its page limit".into(),
        false,
    ))
}

/// Caller holds refresh. Network I/O never holds the state lock or inbox loop.
async fn refresh(session: &CodexSession) -> Result<bool, String> {
    let tasks = &session.background_tasks;
    let revision = {
        let state = tasks.state.lock().await;
        if state.closed || state.disabled {
            return Err("Codex background tasks are not being observed".into());
        }
        state.revision
    };
    // Bound the complete paginated read, not just each page.
    let result = timeout(CALL_TIMEOUT, list(session))
        .await
        .unwrap_or_else(|_| Err(("Codex background terminal list timed out".into(), false)));
    let mut state = tasks.state.lock().await;
    if state.closed {
        return Err("Codex session closed".into());
    }
    let previous = state.view.clone();
    let outcome = match result {
        Ok(rows) => Ok(state.replace(rows, revision)),
        Err((error, unsupported)) => {
            state.disabled = unsupported;
            state.view.observing = false;
            state.view.observation_error = Some(truncate_line(&error, 1024));
            Err(error)
        }
    };
    publish(session, &state, previous).await;
    outcome
}

pub(super) async fn observe(session: CodexSession) {
    loop {
        {
            let _gate = session.background_tasks.refresh.lock().await;
            let _ = refresh(&session).await;
        }
        let delay = {
            let state = session.background_tasks.state.lock().await;
            if state.closed || state.disabled {
                return;
            }
            if !state.view.observing {
                Duration::from_secs(10)
            } else if !state.view.live_background.is_empty() {
                Duration::from_secs(1)
            } else {
                Duration::from_secs(5)
            }
        };
        tokio::select! { _ = sleep(delay) => {}, _ = session.background_tasks.wake.notified() => {} }
    }
}

pub(super) async fn stop(session: &CodexSession, id: &str) -> Result<bool, String> {
    let tasks = &session.background_tasks;
    let _gate = tasks.refresh.lock().await;
    // Refuse historical/foreign ids before any mutation or native lookup.
    let key = tasks
        .state
        .lock()
        .await
        .owned(id)
        .ok_or("This task is not a live background process owned by this session")?;
    if !refresh(session).await? {
        return Err("Codex task state changed; retry with the current task list".into());
    }
    if tasks.state.lock().await.owned(id).as_ref() != Some(&key) {
        return Ok(false);
    }
    let reply = timeout(
        CALL_TIMEOUT,
        session.rpc.call(
            "thread/backgroundTerminals/terminate",
            json!({"threadId":session.native_thread_id.as_ref(),"processId":key.process}),
        ),
    )
    .await
    .map_err(|_| "Codex background terminal stop timed out")?
    .map_err(|error| error.to_string())?;
    let terminated = reply
        .get("terminated")
        .and_then(Value::as_bool)
        .ok_or("Codex stop response omitted terminated")?;
    // Neither a true nor false acknowledgement is a completion event.
    let _ = refresh(session).await;
    Ok(terminated)
}

/// `/ps`: the thread's background terminals, as Codex lists them.
pub(super) async fn listing(session: &CodexSession) -> Result<String, String> {
    let rows = list(session).await.map_err(|(error, _)| error)?;
    Ok(format_listing(&rows))
}

fn format_listing(rows: &[Terminal]) -> String {
    if rows.is_empty() {
        return "No background terminals running.".to_owned();
    }
    let mut text = format!("**Background terminals** ({})\n", rows.len());
    for row in rows {
        text.push_str(&format!(
            "\n- `{}` in `{}`",
            truncate_line(&row.command, 240).replace('`', "'"),
            truncate_line(&row.cwd, 240).replace('`', "'"),
        ));
    }
    text
}

/// `/stop`: every background terminal of the thread stopped
/// (`thread/backgroundTerminals/clean`), as Codex's own `/stop` does.
pub(super) async fn stop_all(session: &CodexSession) -> Result<String, String> {
    let tasks = &session.background_tasks;
    let _gate = tasks.refresh.lock().await;
    timeout(
        CALL_TIMEOUT,
        session.rpc.call(
            "thread/backgroundTerminals/clean",
            json!({"threadId": session.native_thread_id.as_ref()}),
        ),
    )
    .await
    .map_err(|_| "Codex did not stop its background terminals in time.".to_owned())?
    .map_err(|error| format!("Codex could not stop its background terminals: {error}"))?;
    let _ = refresh(session).await;
    Ok("Stopped all background terminals.".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ps_lists_each_terminal_by_its_command_and_folder() {
        assert_eq!(format_listing(&[]), "No background terminals running.");
        let rows = [Terminal {
            item_id: "item-1".into(),
            process_id: "p-1".into(),
            command: "npm run `dev`".into(),
            cwd: "/w/web".into(),
        }];
        assert_eq!(
            format_listing(&rows),
            "**Background terminals** (1)\n\n- `npm run 'dev'` in `/w/web`"
        );
    }

    fn row(item: &str, process: &str) -> Terminal {
        Terminal {
            item_id: item.into(),
            process_id: process.into(),
            command: "local command".into(),
            cwd: std::env::temp_dir().to_string_lossy().into_owned(),
        }
    }

    #[test]
    fn a_stale_list_cannot_resurrect_a_completed_task_or_reopen_a_closed_observer() {
        let mut state = State::default();
        state.replace(vec![row("a", "7")], 0);
        let entry = state.entries.get_mut(&row("a", "7").key()).unwrap();
        entry.completed = true;
        state.view.live_background.clear();
        state.revision += 1;
        assert!(!state.replace(vec![row("a", "7")], 0));
        assert!(state.view.live_background.is_empty());
        assert!(state.replace(vec![row("a", "7")], 1));
        assert!(state.view.live_background.is_empty());
        state.closed = true;
        assert!(!state.replace(vec![row("b", "8")], 1));
    }

    #[test]
    fn disappearance_is_not_completion_and_recycled_process_ids_do_not_reuse_controls() {
        let mut state = State::default();
        state.replace(vec![row("a", "7")], 0);
        let old = state.view.items[0].id.clone();
        state.replace(vec![row("b", "7")], 0);
        assert!(state.owned(&old).is_none());
        assert!(state.view.items[0].status.is_none());
        assert_ne!(state.view.live_background[0].id, old);
        let fresh = state.view.live_background[0].id.clone();
        assert_eq!(state.owned(&fresh).unwrap().item, "b");
        state.view.observing = false;
        assert!(state.owned(&fresh).is_none());
    }

    #[test]
    fn restored_task_ids_are_history_even_if_the_native_ids_match() {
        let mut before = State::default();
        before.replace(vec![row("a", "7")], 0);
        let old = before.view.items[0].id.clone();
        let mut after = State {
            view: before.view,
            ..Default::default()
        };
        assert!(after.owned(&old).is_none());
        after.replace(vec![row("a", "7")], 0);
        assert_ne!(after.view.live_background[0].id, old);
        assert!(after.owned(&old).is_none());
    }

    #[test]
    fn history_is_bounded_without_discarding_live_tasks() {
        let mut state = State::default();
        for i in 0..100 {
            state.replace(vec![row(&format!("item-{i}"), &i.to_string())], 0);
        }
        assert_eq!(state.view.items.len(), HISTORY + 1);
        assert_eq!(state.view.live_background.len(), 1);
        assert!(state.owned(&state.view.live_background[0].id).is_some());
    }
}
