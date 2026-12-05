//! App-server tool lifetimes and bounded command output. Vendor ids stay here;
//! the journal and Desktop continue to receive ordinary Synchord ToolCalls.

use std::collections::HashMap;

use serde_json::Value;
use synchord_protocol::{
    SessionEventKind, ToolCallId, ToolCallStatus, ToolDetail, ToolKind, TurnId,
};

use crate::tool_text::CommandOutput;

pub(super) async fn publish_item(
    session: &super::CodexSession,
    item: &Value,
    completed: bool,
    turn_id: Option<TurnId>,
    native_turn: Option<&str>,
) {
    if let Some(mut event) = super::codex_tool_event(item, completed) {
        if completed {
            super::images::attach_images(
                &mut event,
                item,
                session.event_journal.tool_images().as_ref(),
            );
        }
        session
            .active_tools
            .lock()
            .await
            .track(&mut event, item, turn_id.clone(), native_turn);
        session.emit(turn_id, event).await;
    }
}

#[derive(Clone, Debug)]
struct ActiveTool {
    turn_id: Option<TurnId>,
    native_turn_id: Option<String>,
    survives_turn: bool,
    title: String,
    kind: Option<ToolKind>,
    detail: Option<ToolDetail>,
    output: Option<CommandOutput>,
    output_readable: bool,
    dirty: bool,
}

#[derive(Default)]
pub(super) struct ActiveTools(
    HashMap<ToolCallId, ActiveTool>,
    Option<crate::tool_outputs::ToolOutputStore>,
);

impl ActiveTools {
    pub(super) fn new(store: crate::tool_outputs::ToolOutputStore) -> Self {
        Self(HashMap::new(), Some(store))
    }

    pub(super) fn track(
        &mut self,
        event: &mut SessionEventKind,
        item: &Value,
        turn_id: Option<TurnId>,
        native_turn_id: Option<&str>,
    ) {
        let SessionEventKind::ToolCall {
            tool_call_id,
            title,
            status,
            kind,
            detail,
        } = event
        else {
            return;
        };
        if matches!(status, ToolCallStatus::Pending | ToolCallStatus::InProgress) {
            let output = matches!(detail, Some(ToolDetail::Command { .. })).then(|| {
                let mut output = CommandOutput::default();
                if let Some(text) = item.get("aggregatedOutput").and_then(Value::as_str) {
                    output.push(text);
                }
                output
            });
            let output_readable = output.is_some()
                && self.save(
                    tool_call_id,
                    item.get("aggregatedOutput")
                        .and_then(Value::as_str)
                        .unwrap_or(""),
                    false,
                );
            mark_readable(detail, output_readable);
            self.0.insert(
                tool_call_id.clone(),
                ActiveTool {
                    turn_id,
                    native_turn_id: native_turn_id.map(str::to_owned),
                    survives_turn: item.get("type").and_then(Value::as_str)
                        == Some("commandExecution")
                        && item.get("processId").and_then(Value::as_str).is_some(),
                    title: title.clone(),
                    kind: *kind,
                    detail: detail.clone(),
                    output,
                    output_readable,
                    dirty: false,
                },
            );
        } else {
            let active = self.0.remove(tool_call_id);
            let output_readable = if matches!(detail, Some(ToolDetail::Command { .. })) {
                match item.get("aggregatedOutput").and_then(Value::as_str) {
                    Some(text) => self.save(tool_call_id, text, false),
                    None => active.as_ref().is_some_and(|tool| tool.output_readable),
                }
            } else {
                false
            };
            // A final string, including an empty one, is authoritative. If the
            // server supplies no final output, keep what actually arrived.
            if !item.get("aggregatedOutput").is_some_and(Value::is_string)
                && let Some(ToolDetail::Command { output, .. }) = detail
            {
                *output = active
                    .as_ref()
                    .and_then(|active| active.output.as_ref())
                    .and_then(CommandOutput::snapshot);
            }
            mark_readable(detail, output_readable);
            if active.is_some_and(|active| active.detail == *detail) {
                *detail = None;
            }
        }
    }

    fn save(&self, id: &ToolCallId, text: &str, append: bool) -> bool {
        let Some(store) = &self.1 else {
            return false;
        };
        let result = if append {
            store.append(id, text)
        } else {
            store.replace(id, text)
        };
        if let Err(error) = result {
            store.remove(id);
            eprintln!("Cannot retain Codex command output: {error}");
            return false;
        }
        true
    }

    /// What an in-flight item is about to do, for the approval that guards it.
    ///
    /// The approval request names an `itemId` and little else -- a file-change
    /// approval carries no file list at all -- so the dialog reads the pending
    /// item the reader already tracked. Reusing that value is also what keeps
    /// the dialog and the timeline from describing one call two ways.
    ///
    /// A command's `output` is dropped: the call has not run, and an earlier
    /// stream would be the previous attempt's, not this one's.
    pub(super) fn pending_detail(&self, id: &ToolCallId) -> Option<ToolDetail> {
        match self.0.get(id)?.detail.clone()? {
            ToolDetail::Command {
                command,
                description,
                cwd,
                ..
            } => Some(ToolDetail::Command {
                command,
                description,
                cwd,
                output: None,
                exit_code: None,
                duration_ms: None,
                git_operation: None,
            }),
            other => Some(other),
        }
    }

    pub(super) fn push_output(&mut self, turn_id: &TurnId, params: &Value) {
        let Some(id) = params
            .get("itemId")
            .and_then(Value::as_str)
            .and_then(|id| ToolCallId::parse(id.to_owned()).ok())
        else {
            return;
        };
        let Some(active) = self.0.get_mut(&id) else {
            return;
        };
        if active.turn_id.as_ref() != Some(turn_id)
            || active.native_turn_id.as_deref() != params.get("turnId").and_then(Value::as_str)
            || active.native_turn_id.is_none()
        {
            return;
        }
        if let (Some(output), Some(delta)) = (
            &mut active.output,
            params.get("delta").and_then(Value::as_str),
        ) && !delta.is_empty()
        {
            output.push(delta);
            if active.output_readable
                && let Some(store) = &self.1
                && let Err(error) = store.append(&id, delta)
            {
                store.remove(&id);
                active.output_readable = false;
                eprintln!("Cannot retain Codex command output: {error}");
            }
            active.dirty = true;
        }
    }

    /// Late output/completion belongs to the turn that started this item.
    pub(super) fn owner(&self, id: &str, native_turn: Option<&str>) -> Option<TurnId> {
        let id = ToolCallId::parse(id.to_owned()).ok()?;
        let tool = self.0.get(&id)?;
        (native_turn.is_some() && tool.native_turn_id.as_deref() == native_turn)
            .then(|| tool.turn_id.clone())
            .flatten()
    }

    pub(super) fn finish_all(&mut self) -> Vec<(Option<TurnId>, SessionEventKind)> {
        let mut events = Vec::new();
        for (id, mut tool) in self.0.drain() {
            if tool.dirty
                && let Some(ToolDetail::Command { output, .. }) = &mut tool.detail
            {
                *output = tool.output.as_ref().and_then(CommandOutput::snapshot);
                mark_readable(&mut tool.detail, tool.output_readable);
            }
            events.push((
                tool.turn_id,
                SessionEventKind::ToolCall {
                    tool_call_id: id,
                    title: tool.title,
                    status: ToolCallStatus::Failed,
                    kind: tool.kind,
                    detail: tool.dirty.then_some(tool.detail).flatten(),
                },
            ));
        }
        events
    }

    pub(super) fn flush(&mut self) -> Vec<(Option<TurnId>, SessionEventKind)> {
        self.0
            .iter_mut()
            .filter_map(|(id, active)| {
                if !active.dirty {
                    return None;
                }
                active.dirty = false;
                let Some(ToolDetail::Command { output, .. }) = &mut active.detail else {
                    return None;
                };
                *output = active.output.as_ref().and_then(CommandOutput::snapshot);
                mark_readable(&mut active.detail, active.output_readable);
                Some((
                    active.turn_id.clone(),
                    SessionEventKind::ToolCall {
                        tool_call_id: id.clone(),
                        title: active.title.clone(),
                        status: ToolCallStatus::InProgress,
                        kind: active.kind,
                        detail: active.detail.clone(),
                    },
                ))
            })
            .collect()
    }

    pub(super) fn finish(
        &mut self,
        turn_id: &TurnId,
        status: ToolCallStatus,
    ) -> Vec<SessionEventKind> {
        let ids: Vec<_> = self
            .0
            .iter()
            // A user turn ending (even interrupted) does not terminate a
            // unified-exec process. Wait for its item completion or EOF.
            .filter(|(_, tool)| tool.turn_id.as_ref() == Some(turn_id) && !tool.survives_turn)
            .map(|(id, _)| id.clone())
            .collect();
        ids.into_iter()
            .map(|id| {
                let mut tool = self.0.remove(&id).expect("selected active tool");
                if tool.dirty
                    && let Some(ToolDetail::Command { output, .. }) = &mut tool.detail
                {
                    *output = tool.output.as_ref().and_then(CommandOutput::snapshot);
                    mark_readable(&mut tool.detail, tool.output_readable);
                }
                SessionEventKind::ToolCall {
                    tool_call_id: id,
                    title: tool.title,
                    status: status.clone(),
                    kind: tool.kind,
                    detail: tool.dirty.then_some(tool.detail).flatten(),
                }
            })
            .collect()
    }
}

fn mark_readable(detail: &mut Option<ToolDetail>, readable: bool) {
    if let Some(ToolDetail::Command {
        output: Some(output),
        ..
    }) = detail
    {
        output.output_readable = readable;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn start(tools: &mut ActiveTools, turn: &TurnId) -> SessionEventKind {
        let item = json!({"type":"commandExecution","id":"cmd","command":"cargo test","status":"inProgress"});
        let mut event = super::super::codex_tool_event(&item, false).unwrap();
        tools.track(&mut event, &item, Some(turn.clone()), Some("native-turn"));
        event
    }

    fn delta(text: &str) -> Value {
        json!({"itemId":"cmd","turnId":"native-turn","delta":text})
    }

    fn output(event: &SessionEventKind) -> Option<&str> {
        match event {
            SessionEventKind::ToolCall {
                detail:
                    Some(ToolDetail::Command {
                        output: Some(output),
                        ..
                    }),
                ..
            } => Some(&output.text),
            _ => None,
        }
    }

    #[test]
    fn quiet_running_commands_flush_once_and_final_output_replaces_the_preview() {
        let mut tools = ActiveTools::default();
        let turn = TurnId::new();
        start(&mut tools, &turn);
        tools.push_output(&turn, &delta("first\n"));
        tools.push_output(&turn, &delta("second\n"));
        let events = tools.flush();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0, Some(turn.clone()));
        assert_eq!(output(&events[0].1), Some("first\nsecond\n"));
        assert!(tools.flush().is_empty());
        tools.push_output(&turn, &delta("not yet flushed\n"));
        let item = json!({"type":"commandExecution","id":"cmd","command":"cargo test","status":"completed","aggregatedOutput":"final authoritative output","exitCode":0});
        let mut event = super::super::codex_tool_event(&item, true).unwrap();
        tools.track(&mut event, &item, Some(turn.clone()), Some("native-turn"));
        assert_eq!(output(&event), Some("final authoritative output"));
        tools.push_output(&turn, &delta("late"));
        assert!(tools.flush().is_empty());
    }

    #[test]
    fn cancelled_or_failed_tools_keep_the_unflushed_tail() {
        for status in [ToolCallStatus::Cancelled, ToolCallStatus::Failed] {
            let mut tools = ActiveTools::default();
            let turn = TurnId::new();
            start(&mut tools, &turn);
            tools.push_output(&turn, &delta("last output before stop"));
            let events = tools.finish(&turn, status.clone());
            assert_eq!(events.len(), 1);
            assert_eq!(output(&events[0]), Some("last output before stop"));
            assert!(
                matches!(&events[0], SessionEventKind::ToolCall { status: actual, .. } if *actual == status)
            );
            assert!(tools.flush().is_empty());
        }
    }

    #[test]
    fn final_missing_output_keeps_the_stream_but_empty_output_clears_it() {
        for final_output in [Value::Null, json!("")] {
            let mut tools = ActiveTools::default();
            let turn = TurnId::new();
            start(&mut tools, &turn);
            tools.push_output(&turn, &delta("preview"));
            let item = json!({"type":"commandExecution","id":"cmd","command":"cargo test","status":"completed","aggregatedOutput":final_output});
            let mut event = super::super::codex_tool_event(&item, true).unwrap();
            tools.track(&mut event, &item, Some(turn), Some("native-turn"));
            assert_eq!(
                output(&event),
                if final_output.is_null() {
                    Some("preview")
                } else {
                    None
                }
            );
        }
    }

    #[test]
    fn output_belongs_to_the_exact_item_and_both_turn_identities() {
        let mut tools = ActiveTools::default();
        let turn = TurnId::new();
        start(&mut tools, &turn);
        tools.push_output(&TurnId::new(), &delta("wrong Synchord turn"));
        tools.push_output(
            &turn,
            &json!({"itemId":"cmd","turnId":"other","delta":"wrong native turn"}),
        );
        tools.push_output(
            &turn,
            &json!({"itemId":"other","turnId":"native-turn","delta":"wrong item"}),
        );
        assert!(tools.flush().is_empty());
        assert!(
            tools
                .finish(&TurnId::new(), ToolCallStatus::Cancelled)
                .is_empty()
        );
        tools.push_output(&turn, &delta("correct"));
        assert_eq!(output(&tools.flush()[0].1), Some("correct"));
    }
}
