//! Projection of agy 1.2.11's gemini_coder.Step and exa.cortex_pb messages.
//! Field numbers were checked against the installed binary's descriptors;
//! see the CLI capability audit. This is not a recursive string extractor.
use std::collections::HashSet;

use synchord_protocol::{
    SessionEvent, SessionEventKind, SessionId, ToolCallId, ToolCallStatus, ToolDetail, ToolKind,
    ToolText, TurnId, TurnStatus,
};

use super::wire::Message;
use crate::antigravity_server::progress;

pub(super) struct Transcript {
    pub(super) events: Vec<SessionEvent>,
    pub(super) notes: Vec<String>,
    pub(super) complete: bool,
    pub(super) busy: bool,
    turn: Option<TurnId>,
    terminal: Option<(TurnStatus, &'static str)>,
    pending: HashSet<ToolCallId>,
    /// The turn's plan, from Antigravity's own progress list and focus line.
    plan: progress::Plan,
    tail: super::super::tail::EventTail,
    pub(super) truncated: bool,
}

impl Default for Transcript {
    fn default() -> Self {
        Self {
            events: Vec::new(),
            notes: Vec::new(),
            complete: true,
            busy: false,
            turn: None,
            terminal: None,
            pending: HashSet::new(),
            plan: progress::Plan::default(),
            tail: super::super::tail::EventTail::default(),
            truncated: false,
        }
    }
}

impl Transcript {
    pub(super) fn note(&mut self, note: impl Into<String>) {
        let note = note.into();
        if self.notes.len() < 32 && !self.notes.contains(&note) {
            self.notes.push(note);
        }
    }

    fn emit(&mut self, event: SessionEventKind) -> Result<(), String> {
        self.tail.push(SessionEvent {
            session_id: SessionId::parse("native-history-preview").expect("static ID"),
            seq: 1,
            turn_id: self.turn.clone(),
            event,
        })
    }

    fn end_turn(&mut self) -> Result<(), String> {
        if self.turn.is_some() {
            match self.terminal.take().filter(|_| self.pending.is_empty()) {
                Some((status, reason)) => self.emit(SessionEventKind::TurnCompleted {
                    status,
                    stop_reason: format!("Antigravity history: {reason}"),
                })?,
                None => {
                    self.complete = false;
                    self.note(
                        "A native turn has no verified terminal; its completion is not inferred.",
                    );
                }
            }
        }
        self.pending.clear();
        self.turn = None;
        Ok(())
    }

    pub(super) fn finish(mut self) -> Result<Self, String> {
        self.end_turn()?;
        let (events, cut) = std::mem::take(&mut self.tail).finish();
        self.events = events;
        self.truncated |= cut;
        Ok(self)
    }

    pub(super) fn step(
        &mut self,
        idx: i64,
        kind: u64,
        status: u64,
        blob: &[u8],
    ) -> Result<(), String> {
        let step = Message::parse(blob)?;
        if step.number(1)? != kind || step.number(4)? != status {
            return Err("Antigravity step envelope disagrees with its SQLite row".into());
        }
        if matches!(status, 1 | 2 | 8 | 9 | 11) {
            self.busy = true;
            self.complete = false;
        } else if !matches!(status, 3 | 4 | 5 | 6 | 7 | 12) {
            self.complete = false;
            self.note(format!(
                "Native step {idx} has unsupported status {status}."
            ));
        }
        if kind == 14 {
            self.end_turn()?;
            let input = required(&step, 19)?;
            let mut prompt = input.text(2)?.to_owned();
            if prompt.is_empty() {
                prompt = input.text(1)?.to_owned(); // Legacy query field.
            }
            if prompt.is_empty() {
                for item in input.repeated(3)? {
                    prompt.push_str(Message::parse(item)?.text(1)?);
                }
            }
            if !input.repeated(5)?.is_empty() || !input.repeated(9)?.is_empty() {
                self.note("Native attachment bytes are not copied into this transcript.");
            }
            self.turn = Some(
                TurnId::parse(format!("antigravity-history-turn-{idx}"))
                    .map_err(|e| e.to_string())?,
            );
            self.plan = progress::Plan::default();
            self.emit(SessionEventKind::TurnStarted {
                prompt,
                skill: None,
                attachments: Vec::new(),
                mentions: Vec::new(),
                origin: None,
            })?;
            return Ok(());
        }
        // These are native context/housekeeping, not user or assistant messages.
        if matches!(kind, 23 | 90 | 101) {
            self.note("Native checkpoint, ephemeral and system context records are not replayed as messages.");
            return Ok(());
        }
        if kind == 98 {
            self.complete = false;
            self.note("Native conversation-history context cannot reconstruct the earlier turns.");
            return Ok(());
        }
        if self.turn.is_none() {
            self.complete = false;
            self.note("Some native steps precede the first readable user turn.");
            return Ok(());
        }
        self.terminal = None;
        match kind {
            15 => self.planner(&payload(&step, 20, status)?, status)?,
            2 => {
                let finish = required(&step, 12)?;
                self.text(false, finish.text(2)?)?;
                if !finish.repeated(1)?.is_empty() {
                    self.complete = false;
                    self.note("Native structured finish output is not decoded.");
                }
                if status == 3 {
                    self.terminal = Some((TurnStatus::Completed, "finish"));
                }
            }
            17 => {
                let error = required(&step, 24)?.message(3)?;
                let text = error.text(1)?;
                self.emit(SessionEventKind::ProtocolError {
                    message: if text.is_empty() {
                        "Native error"
                    } else {
                        text
                    }
                    .into(),
                })?;
                if matches!(status, 3 | 7) {
                    self.pending.clear();
                    self.terminal = Some((TurnStatus::Failed, "error message"));
                }
            }
            7 | 8 | 21 | 38 | 132 => self.tool(&step, kind, status)?,
            _ => {
                self.complete = false;
                self.note(format!(
                    "Native step {idx} has unsupported type {kind}; it was not decoded."
                ));
            }
        }
        Ok(())
    }

    fn text(&mut self, thinking: bool, text: &str) -> Result<(), String> {
        if !text.is_empty() {
            self.emit(if thinking {
                SessionEventKind::AgentThoughtChunk {
                    text: text.to_owned(),
                }
            } else {
                SessionEventKind::AgentMessageChunk {
                    text: text.to_owned(),
                }
            })?;
        }
        Ok(())
    }

    fn planner(&mut self, planner: &Message<'_>, status: u64) -> Result<(), String> {
        // Only display thinking. Raw thinking and signatures are opaque.
        if planner.number(5)? == 0 {
            self.text(true, planner.text(3)?)?;
        }
        let modified = planner.text(8)?;
        self.text(
            false,
            if modified.is_empty() {
                planner.text(1)?
            } else {
                modified
            },
        )?;
        let calls = planner.repeated(7)?;
        for call in &calls {
            let call = Call::read(&Message::parse(call)?)?;
            // Antigravity's own progress list and focus line: the turn's
            // plan when their step comes, not rows (progress.rs).
            if progress::is_progress(&call.name) {
                continue;
            }
            if !self.pending.insert(call.id.clone()) {
                return Err("Antigravity repeats a pending tool-call identity".into());
            }
            self.emit(call.event(ToolCallStatus::InProgress, None))?;
        }
        if calls.is_empty() && status == 3 {
            self.terminal = match planner.number(12)? {
                2 => Some((TurnStatus::Completed, "stop pattern")),
                3 => Some((TurnStatus::Completed, "output token limit")),
                16 => Some((TurnStatus::Cancelled, "client canceled")),
                11 | 13 | 14 | 17..=20 => Some((TurnStatus::Failed, "planner error")),
                _ => None,
            };
        } else if matches!(status, 5 | 6 | 12) {
            self.pending.clear();
            self.terminal = Some((
                TurnStatus::Cancelled,
                if status == 5 {
                    "planner cleared"
                } else {
                    "planner canceled"
                },
            ));
        } else if matches!(status, 4 | 7) {
            self.pending.clear();
            self.terminal = Some((TurnStatus::Failed, "planner error"));
        }
        Ok(())
    }

    fn tool(&mut self, step: &Message<'_>, kind: u64, status: u64) -> Result<(), String> {
        let metadata = step.message(5)?;
        let call =
            Call::read(&metadata.message(if metadata.bytes(29)?.is_some() { 29 } else { 4 })?)?;
        if progress::is_progress(&call.name) {
            let arguments = serde_json::from_str(&call.arguments).unwrap_or_default();
            if let Some(event) =
                progress::read(&call.name, &arguments).and_then(|said| self.plan.take(said))
            {
                self.emit(event)?;
            }
            return Ok(());
        }
        let output = match kind {
            132 => {
                let result = payload(step, 140, status)?.message(2)?;
                if !result.text(7)?.is_empty() || !result.repeated(4)?.is_empty() {
                    self.note("Native external output and media are referenced only; their contents are not fetched.");
                }
                result.text(1)?.to_owned()
            }
            21 => {
                let run = payload(step, 28, status)?;
                let combined = run.message(if run.bytes(21)?.is_some() { 21 } else { 26 })?;
                if !combined.text(1)?.is_empty() {
                    combined.text(1)?.into()
                } else if !combined.text(2)?.is_empty() {
                    self.note("A native command contains only its recorded truncated output.");
                    combined.text(2)?.into()
                } else {
                    format!("{}{}", run.text(4)?, run.text(5)?)
                }
            }
            8 => payload(step, 14, status)?.text(4)?.into(),
            7 => payload(step, 13, status)?.text(3)?.into(),
            38 => {
                let mcp = payload(step, 47, status)?;
                if !mcp.text(8)?.is_empty()
                    || !mcp.repeated(5)?.is_empty()
                    || !mcp.repeated(6)?.is_empty()
                {
                    self.note("Native external output and media are referenced only; their contents are not fetched.");
                }
                mcp.text(3)?.into()
            }
            _ => unreachable!(),
        };
        let error = step.message(31)?;
        let user_error = error.text(1)?;
        let short_error = error.text(2)?;
        let status = match status {
            3 if user_error.is_empty() => ToolCallStatus::Completed,
            3 | 4 | 7 => ToolCallStatus::Failed,
            5 | 6 | 12 => ToolCallStatus::Cancelled,
            _ => ToolCallStatus::InProgress,
        };
        if status == ToolCallStatus::InProgress {
            self.pending.insert(call.id.clone());
        } else {
            self.pending.remove(&call.id);
        }
        let output = if !user_error.is_empty() {
            user_error.into()
        } else if status == ToolCallStatus::Failed && !short_error.is_empty() {
            short_error.into()
        } else {
            output
        };
        self.emit(call.event(status, (!output.is_empty()).then_some(output)))
    }
}

fn required<'a>(message: &Message<'a>, field: u32) -> Result<Message<'a>, String> {
    Message::parse(
        message
            .bytes(field)?
            .ok_or("Antigravity step omitted its typed payload")?,
    )
}

/// Failed, cleared, canceled, or skipped steps can be persisted before their typed payload submessage is populated.
fn payload<'a>(message: &Message<'a>, field: u32, status: u64) -> Result<Message<'a>, String> {
    match message.bytes(field)? {
        Some(bytes) => Message::parse(bytes),
        None if matches!(status, 4 | 5 | 6 | 7 | 12) => Message::parse(&[]),
        None => Err("Antigravity step omitted its typed payload".into()),
    }
}

struct Call {
    id: ToolCallId,
    name: String,
    arguments: String,
}

impl Call {
    fn read(message: &Message<'_>) -> Result<Self, String> {
        let id = message.text(1)?;
        let name = message.text(2)?;
        super::super::validate_opaque(id, "native tool-call ID", 1024)?;
        super::super::validate_opaque(name, "native tool name", 256)?;
        Ok(Self {
            id: ToolCallId::parse(format!("antigravity-history-tool-{id}"))
                .map_err(|e| e.to_string())?,
            name: name.into(),
            arguments: message.text(3)?.into(),
        })
    }

    fn event(self, status: ToolCallStatus, output: Option<String>) -> SessionEventKind {
        let output = output.map(|text| ToolText {
            text,
            output_readable: false,
            omitted_bytes: None,
        });
        let arguments = serde_json::from_str::<serde_json::Value>(&self.arguments).ok();
        let command = arguments
            .as_ref()
            .and_then(|v| v.get("CommandLine")?.as_str());
        let (kind, detail) = if self.name == "run_command"
            && let Some(command) = command
        {
            (
                ToolKind::Execute,
                ToolDetail::Command {
                    command: command.into(),
                    description: crate::tool_text::description(arguments.as_ref().and_then(|v| {
                        v.get("toolSummary")
                            .or_else(|| v.get("toolAction"))?
                            .as_str()
                    })),
                    cwd: arguments
                        .as_ref()
                        .and_then(|v| v.get("Cwd")?.as_str())
                        .map(str::to_owned),
                    output,
                    exit_code: None,
                    duration_ms: None,
                    git_operation: None,
                },
            )
        } else {
            (
                match self.name.as_str() {
                    "view_file" | "view_file_outline" | "list_dir" | "read_file" => ToolKind::Read,
                    "grep_search" | "find_by_name" | "search_web" | "code_search" => {
                        ToolKind::Search
                    }
                    "write_to_file"
                    | "replace_file_content"
                    | "multi_replace_file_content"
                    | "write_file"
                    | "edit_file" => ToolKind::Edit,
                    "call_mcp_tool" => ToolKind::Mcp,
                    "invoke_subagent" | "browser_subagent" | "define_subagent"
                    | "manage_subagents" | "swarm" | "run_workflow" => ToolKind::Agent,
                    _ => ToolKind::Other,
                },
                ToolDetail::Text {
                    input: (!self.arguments.is_empty()).then_some(ToolText {
                        text: self.arguments,
                        output_readable: false,
                        omitted_bytes: None,
                    }),
                    output,
                    images: None,
                },
            )
        };
        SessionEventKind::ToolCall {
            tool_call_id: self.id,
            title: self.name.replace('_', " "),
            status,
            kind: Some(kind),
            detail: Some(detail),
        }
    }
}

#[cfg(test)]
#[path = "decode_tests.rs"]
mod tests;
