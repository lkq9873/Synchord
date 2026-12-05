//! Shell commands entered by the user on a transport without a shell action.
mod handoff;

use std::io;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::json;
use synchord_protocol::{
    AgentKind, ApprovalDetail, ApprovalId, ApprovalOption, ApprovalRequest, ApprovalResponse,
    RpcClient, SessionEventKind, SessionSnapshot, ToolCallId, ToolCallStatus, ToolDetail, ToolKind,
    ToolText, TurnId, TurnStatus,
};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::Notify;
use tokio::time::timeout;

use crate::event_journal::EventJournal;
use crate::tool_text;

const TITLE: &str = "Run shell command";
const COMMAND_FINISHED: &str = "synchord_user_shell";
const COMMAND_TIMEOUT: Duration = Duration::from_secs(120);
const APPROVAL_TIMEOUT: Duration = Duration::from_secs(300);

pub(crate) fn validate_command(command: &str) -> Result<(), String> {
    if command.len() > 16 * 1024 || command.contains('\0') {
        return Err(
            "A shell command can contain up to 16 KiB of text and cannot contain NUL bytes.".into(),
        );
    }
    Ok(())
}

#[derive(Default)]
pub(crate) struct ShellState {
    active: Mutex<Option<(TurnId, Arc<Notify>)>>,
    // None means the saved timeline has not been checked since the last shell
    // action. Once read, ordinary sends need no further journal I/O.
    context: tokio::sync::Mutex<Option<Option<String>>>,
}

impl ShellState {
    pub(crate) fn begin(&self, turn: &TurnId) -> Arc<Notify> {
        let cancel = Arc::new(Notify::new());
        *self.active.lock().expect("shell state") = Some((turn.clone(), cancel.clone()));
        cancel
    }

    pub(crate) fn cancel(&self, turn: Option<&TurnId>) -> bool {
        if let Some((id, cancel)) = self.active.lock().expect("shell state").as_ref()
            && turn.is_none_or(|turn| turn == id)
        {
            cancel.notify_one();
            return true;
        }
        false
    }

    pub(crate) fn running(&self, turn: &TurnId) -> bool {
        self.active
            .lock()
            .expect("shell state")
            .as_ref()
            .is_some_and(|(id, _)| id == turn)
    }

    pub(crate) fn finish(&self, turn: &TurnId) {
        let mut active = self.active.lock().expect("shell state");
        if active.as_ref().is_some_and(|(id, _)| id == turn) {
            active.take();
        }
    }

    pub(crate) async fn recorded(&self) {
        *self.context.lock().await = None;
    }

    pub(crate) async fn delivered(&self) {
        *self.context.lock().await = Some(None);
    }

    pub(crate) async fn pending(
        &self,
        journal: &EventJournal,
        prompt: &str,
        allow_commands: bool,
    ) -> Option<String> {
        if allow_commands && crate::session::slash_command_name(prompt).is_some() {
            return None;
        }
        let mut context = self.context.lock().await;
        if let Some(cached) = context.as_ref() {
            return cached.clone();
        }
        let root = journal.root().to_owned();
        let id = journal.session_id().clone();
        let loaded = tokio::task::spawn_blocking(move || handoff::load(&root, &id)).await;
        match loaded {
            Ok(Ok(value)) => {
                *context = Some(value.clone());
                value
            }
            Ok(Err(error)) => {
                eprintln!("agentd: could not read prior shell results: {error}");
                None
            }
            Err(error) => {
                eprintln!("agentd: could not read prior shell results: {error}");
                None
            }
        }
    }
}

pub(crate) struct Run<'a> {
    pub(crate) desktop: &'a RpcClient,
    pub(crate) snapshot: &'a SessionSnapshot,
    pub(crate) agent: AgentKind,
    pub(crate) turn: &'a TurnId,
    pub(crate) command: &'a str,
    pub(crate) cancel: Arc<Notify>,
}

pub(crate) struct Outcome {
    pub(crate) status: TurnStatus,
    pub(crate) reason: &'static str,
}

impl Run<'_> {
    pub(crate) async fn execute<F, Fut>(self, mut emit: F) -> Outcome
    where
        F: FnMut(SessionEventKind) -> Fut + Send,
        Fut: std::future::Future<Output = ()> + Send,
    {
        let approval =
            (!crate::full_access::in_full_access(self.agent, &self.snapshot.config_options))
                .then(ApprovalId::new);
        let tool_id = ToolCallId::new();
        let result = tokio::select! {
            biased;
            _ = self.cancel.notified() => ShellResult::Cancelled,
            result = async {
                if let Some(id) = approval.as_ref() {
                    let request = self.approval(id.clone());
                    emit(SessionEventKind::ApprovalRequested {
                        approval_id: id.clone(),
                        title: request.title.clone(),
                        options: request.options.clone(),
                        detail: request.detail.clone(),
                    }).await;
                    if let Err(message) = ask(self.desktop, request).await {
                        return ShellResult::Refused(message);
                    }
                }
                emit(self.tool(tool_id.clone(), ToolCallStatus::InProgress, None, None, None)).await;
                match timeout(COMMAND_TIMEOUT, capture(self.command, self.snapshot.workspace_path.as_str())).await {
                    Ok(Ok(result)) => result,
                    Ok(Err(error)) => ShellResult::Failed(format!("Could not run the shell command: {error}")),
                    Err(_) => ShellResult::Failed("The shell command timed out after 120 seconds.".into()),
                }
            } => result,
        };
        if let Some(id) = approval {
            let _ = self
                .desktop
                .notify("approval.dismiss", json!({"approvalId":id}))
                .await;
        }
        let (status, reason, tool_status, output, code, duration) = match result {
            ShellResult::Exited {
                success,
                output,
                code,
                duration,
            } => (
                if success {
                    TurnStatus::Completed
                } else {
                    TurnStatus::Failed
                },
                COMMAND_FINISHED,
                if success {
                    ToolCallStatus::Completed
                } else {
                    ToolCallStatus::Failed
                },
                output,
                code,
                Some(duration),
            ),
            ShellResult::Refused(text) => (
                TurnStatus::Cancelled,
                "shell_approval_refused",
                ToolCallStatus::Cancelled,
                Some(tool_text::head(&text, tool_text::TEXT_LIMIT)),
                None,
                None,
            ),
            ShellResult::Cancelled => (
                TurnStatus::Cancelled,
                "shell_cancelled",
                ToolCallStatus::Cancelled,
                None,
                None,
                None,
            ),
            ShellResult::Failed(text) => (
                TurnStatus::Failed,
                "shell_failed",
                ToolCallStatus::Failed,
                Some(tool_text::head(&text, tool_text::TEXT_LIMIT)),
                None,
                None,
            ),
        };
        emit(self.tool(tool_id, tool_status, output, code, duration)).await;
        Outcome { status, reason }
    }

    fn detail(
        &self,
        output: Option<ToolText>,
        exit_code: Option<i32>,
        duration_ms: Option<u64>,
    ) -> ToolDetail {
        ToolDetail::Command {
            command: self.command.into(),
            description: None,
            cwd: Some(self.snapshot.workspace_path.as_str().into()),
            output,
            exit_code,
            duration_ms,
            git_operation: None,
        }
    }

    fn tool(
        &self,
        id: ToolCallId,
        status: ToolCallStatus,
        output: Option<ToolText>,
        code: Option<i32>,
        duration: Option<u64>,
    ) -> SessionEventKind {
        SessionEventKind::ToolCall {
            tool_call_id: id,
            title: TITLE.into(),
            kind: Some(ToolKind::Execute),
            status,
            detail: Some(self.detail(output, code, duration)),
        }
    }

    fn approval(&self, id: ApprovalId) -> ApprovalRequest {
        ApprovalRequest {
            session_id: self.snapshot.session_id.clone(),
            turn_id: self.turn.clone(),
            approval_id: id,
            title: TITLE.into(),
            options: [("accept", "Allow once"), ("decline", "Deny")]
                .into_iter()
                .map(|(id, label)| ApprovalOption {
                    option_id: id.into(),
                    label: label.into(),
                })
                .collect(),
            detail: Some(ApprovalDetail {
                tool: Some(self.detail(None, None, None)),
                reason: Some("Synchord runs this command outside the Agent's sandbox.".into()),
                ..ApprovalDetail::default()
            }),
        }
    }
}

async fn ask(desktop: &RpcClient, request: ApprovalRequest) -> Result<(), String> {
    let payload = serde_json::to_value(request).expect("approval serializes");
    let response = timeout(APPROVAL_TIMEOUT, desktop.call("approval.request", payload))
        .await
        .map_err(|_| "Shell command approval timed out.".to_owned())?
        .map_err(|error| format!("Shell command approval was unavailable: {error}"))?;
    if serde_json::from_value::<ApprovalResponse>(response)
        .is_ok_and(|answer| answer.option_id.as_deref() == Some("accept"))
    {
        Ok(())
    } else {
        Err("Shell command was not approved.".into())
    }
}

enum ShellResult {
    Refused(String),
    Cancelled,
    Failed(String),
    Exited {
        success: bool,
        output: Option<ToolText>,
        code: Option<i32>,
        duration: u64,
    },
}

async fn capture(script: &str, cwd: &str) -> io::Result<ShellResult> {
    let started = Instant::now();
    let mut command = crate::shell_command::command(script);
    command
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = crate::process_tree::ProcessTree::spawn(&mut command)?;
    let stdout = child.stdout().expect("piped stdout");
    let stderr = child.stderr().expect("piped stderr");
    let (status, stdout, stderr) =
        tokio::try_join!(child.wait(), capture_pipe(stdout), capture_pipe(stderr))?;
    let output = match (stdout, stderr) {
        (Some(out), Some(err)) => {
            let mut output = tool_text::head_and_tail(
                &format!("{}\n\nStderr:\n{}", out.text, err.text),
                tool_text::COMMAND_OUTPUT_LIMIT,
            );
            let omitted = out.omitted_bytes.unwrap_or(0)
                + err.omitted_bytes.unwrap_or(0)
                + output.omitted_bytes.unwrap_or(0);
            output.omitted_bytes = (omitted != 0).then_some(omitted);
            Some(output)
        }
        (out, err) => out.or(err),
    };
    Ok(ShellResult::Exited {
        success: status.success(),
        output,
        code: status.code(),
        duration: started.elapsed().as_millis() as u64,
    })
}

async fn capture_pipe(mut pipe: impl AsyncRead + Unpin) -> io::Result<Option<ToolText>> {
    const LIMIT: usize = tool_text::COMMAND_OUTPUT_LIMIT;
    let mut head = Vec::new();
    let mut tail = Vec::new();
    let mut total = 0_u64;
    let mut bytes = [0_u8; 4096];
    loop {
        let read = pipe.read(&mut bytes).await?;
        if read == 0 {
            break;
        }
        total = total.saturating_add(read as u64);
        let take = (LIMIT / 4 - head.len()).min(read);
        head.extend_from_slice(&bytes[..take]);
        tail.extend_from_slice(&bytes[take..read]);
        if tail.len() > LIMIT - head.len() {
            tail.drain(..tail.len() - (LIMIT - head.len()));
        }
    }
    if total == 0 {
        return Ok(None);
    }
    let omitted = total.saturating_sub((head.len() + tail.len()) as u64);
    let text = if omitted == 0 {
        head.extend(tail);
        String::from_utf8_lossy(&head).into_owned()
    } else {
        format!(
            "{}\n…\n{}",
            String::from_utf8_lossy(&head),
            String::from_utf8_lossy(&tail)
        )
    };
    Ok(Some(ToolText {
        text,
        omitted_bytes: (omitted != 0).then_some(omitted),
        output_readable: false,
    }))
}
