//! Muse's tool calls as Synchord's tool records.
//!
//! MSP reports a tool as a `toolCall` item: `tool` names it, `args` is the
//! model's argument JSON verbatim, `status` is `inProgress` until it ends, and
//! `visibleOutput` is the bounded result text, streamed meanwhile as
//! `item/delta` with `field: "output"`. An edit adds `patchSummary`; its patch
//! body is fetched through `item/readOutput` by `muse_msp_patches`; this stream
//! retains its per-file records through the item's later revisions.
use std::collections::HashMap;

use serde_json::Value;
use synchord_protocol::{
    FileChangeKind, SessionEventKind, ToolCallId, ToolCallStatus, ToolDetail, ToolFileChange,
    ToolKind, ToolText,
};

use crate::tool_text::{self, CommandOutput};

/// Tool calls one turn may hold open; past it, new ones are not followed.
const MAX_TOOLS: usize = 1024;

struct Tool {
    title: String,
    kind: ToolKind,
    detail: Option<ToolDetail>,
    patch: Option<Vec<ToolFileChange>>,
    revision: u64,
    output: CommandOutput,
    dirty: bool,
    done: bool,
    /// Sent to the background (`background: true`): it outlives its turn.
    background: bool,
}

/// One turn's tool calls, by item id.
#[derive(Default)]
pub(crate) struct MspToolStream {
    tools: HashMap<String, Tool>,
}

impl MspToolStream {
    /// Fold one item notification. A tool's start and each newer revision
    /// answer with its record; output deltas are held for `flush`.
    pub(crate) fn apply(&mut self, method: &str, params: &Value) -> Option<SessionEventKind> {
        if method == "item/delta" {
            let tool = self
                .tools
                .get_mut(params.get("itemId").and_then(Value::as_str)?)?;
            if tool.done || params.get("field").and_then(Value::as_str) != Some("output") {
                return None;
            }
            let delta = params.get("delta").and_then(Value::as_str)?;
            if !delta.is_empty() {
                tool.output.push(delta);
                tool.dirty = true;
            }
            return None;
        }
        let item = params.get("item")?;
        // A workflow and a subagent are rows too: work the model started,
        // which runs on past the turn that started it.
        let item_kind = item.get("kind").and_then(Value::as_str)?;
        if !matches!(item_kind, "toolCall" | "workflow" | "subagent") {
            return None;
        }
        if item_kind == "workflow" {
            let run = item
                .get("workflowRunId")
                .and_then(Value::as_str)
                .unwrap_or("");
            let childless_resume = crate::muse_msp_workflows::is_resume_item(item, run)
                && item
                    .get("children")
                    .and_then(Value::as_array)
                    .is_some_and(Vec::is_empty);
            if crate::muse_msp_workflows::is_reconciler(item) || childless_resume {
                // Routing, not work: no row for the resume's reconciler,
                // and none for a continuation before its child arrives.
                return None;
            }
        }
        let id = item
            .get("itemId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty() && id.len() <= 512)?;
        let revision = item.get("revision").and_then(Value::as_u64).unwrap_or(0);
        if !self.tools.contains_key(id) && self.tools.len() >= MAX_TOOLS {
            return None;
        }
        let tool = self.tools.entry(id.to_owned()).or_insert_with(|| Tool {
            title: String::new(),
            kind: ToolKind::Other,
            detail: None,
            patch: None,
            revision: 0,
            output: CommandOutput::default(),
            dirty: false,
            done: false,
            background: false,
        });
        if tool.revision > 0 && revision <= tool.revision {
            return None;
        }
        tool.revision = revision;
        let status = tool_status(item);
        tool.done = status != ToolCallStatus::InProgress;
        tool.background |= item_kind != "toolCall"
            || item.get("background").and_then(Value::as_bool) == Some(true);
        let name = item.get("tool").and_then(Value::as_str).unwrap_or("tool");
        let args = item
            .get("args")
            .and_then(Value::as_str)
            .and_then(|args| serde_json::from_str::<Value>(args).ok())
            .unwrap_or(Value::Null);
        // The item's own text is the whole visible output; until it comes,
        // what streamed so far stands in.
        let output = item
            .get("visibleOutput")
            .and_then(Value::as_str)
            .filter(|output| !output.is_empty())
            .map(|output| {
                let mut shown = tool_text::head_and_tail(output, tool_text::COMMAND_OUTPUT_LIMIT);
                shown.output_readable = stored_output(item).is_some();
                // Muse keeps the whole output when its view shows less
                // (`outputRef`, read with `item/readOutput`): what is not
                // shown is counted, so a reader can ask for it.
                if let Some((_, stored)) = stored_output(item)
                    && stored > output.len() as u64
                {
                    let omitted = shown.omitted_bytes.unwrap_or(0) + (stored - output.len() as u64);
                    shown.omitted_bytes = Some(omitted);
                }
                shown
            })
            .or_else(|| tool.output.snapshot());
        let failure = item
            .get("failureReason")
            .and_then(Value::as_str)
            .filter(|reason| !reason.trim().is_empty());
        let view = match item_kind {
            "workflow" => {
                let workflow = crate::muse_msp_workflows::Workflow::read(item)?;
                (
                    workflow.name.clone(),
                    ToolKind::Agent,
                    Some(workflow.detail()),
                )
            }
            "subagent" => {
                let (title, detail) = crate::muse_msp_workflows::subagent_view(item);
                (title, ToolKind::Agent, Some(detail))
            }
            _ => tool_view(name, &args, output, failure),
        };
        tool.title = view.0;
        tool.kind = view.1;
        tool.detail = tool
            .patch
            .as_ref()
            .map(|changes| ToolDetail::FileChanges {
                changes: changes.clone(),
            })
            .or(view.2);
        tool.dirty = false;
        Some(SessionEventKind::ToolCall {
            tool_call_id: tool_call_id(id)?,
            title: tool.title.clone(),
            status,
            kind: Some(tool.kind),
            detail: tool.detail.clone(),
        })
    }

    /// Keep the fetched server patch through later revisions of this item.
    pub(crate) fn retain_patch(&mut self, id: &str, changes: Vec<ToolFileChange>) {
        if let Some(tool) = self.tools.get_mut(id) {
            tool.detail = Some(ToolDetail::FileChanges {
                changes: changes.clone(),
            });
            tool.patch = Some(changes);
        }
    }

    /// Records for running tools whose output grew since they were last sent.
    pub(crate) fn flush(&mut self) -> Vec<SessionEventKind> {
        let mut events = Vec::new();
        for (id, tool) in &mut self.tools {
            if !tool.dirty || tool.done {
                continue;
            }
            tool.dirty = false;
            let output = tool.output.snapshot();
            match &mut tool.detail {
                Some(ToolDetail::Command { output: shown, .. }) => *shown = output,
                Some(ToolDetail::Text { output: shown, .. }) => *shown = output,
                _ => continue,
            }
            if let Some(tool_call_id) = tool_call_id(id) {
                events.push(SessionEventKind::ToolCall {
                    tool_call_id,
                    title: tool.title.clone(),
                    status: ToolCallStatus::InProgress,
                    kind: Some(tool.kind),
                    detail: tool.detail.clone(),
                });
            }
        }
        events
    }

    /// Close the tools a turn left running: the turn's end is theirs too --
    /// except for those sent to the background, which outlive the turn. They
    /// come back as a stream of their own, to be followed until they end.
    pub(crate) fn finish(&mut self, cancelled: bool) -> (Vec<SessionEventKind>, MspToolStream) {
        let mut events = Vec::new();
        let mut kept = MspToolStream::default();
        for (id, tool) in self.tools.drain() {
            if tool.done {
                continue;
            }
            if tool.background {
                kept.tools.insert(id, tool);
                continue;
            }
            if let Some(tool_call_id) = tool_call_id(&id) {
                events.push(SessionEventKind::ToolCall {
                    tool_call_id,
                    title: tool.title,
                    status: if cancelled {
                        ToolCallStatus::Cancelled
                    } else {
                        ToolCallStatus::Failed
                    },
                    kind: Some(tool.kind),
                    detail: None,
                });
            }
        }
        (events, kept)
    }

    /// End every tool still open, background ones included: their host is
    /// gone.
    pub(crate) fn abandon(&mut self, cancelled: bool) -> Vec<SessionEventKind> {
        for tool in self.tools.values_mut() {
            tool.background = false;
        }
        self.finish(cancelled).0
    }

    /// Whether this stream follows the tool `id`: item deltas name no turn.
    pub(crate) fn follows(&self, id: &str) -> bool {
        self.tools.contains_key(id)
    }

    /// Whether any tool it follows is still running.
    pub(crate) fn running(&self) -> bool {
        self.tools.values().any(|tool| !tool.done)
    }
}

/// A tool's whole output as Muse stores it, when its bytes can be served:
/// the `outputRef` id and its stored length (SS4.5.5, Muse Code 1.4).
pub(crate) fn stored_output(item: &Value) -> Option<(&str, u64)> {
    let stored = item.get("outputRef")?;
    if stored.get("availability").and_then(Value::as_str) != Some("available") {
        return None;
    }
    Some((
        stored.get("id")?.as_str()?,
        stored.get("byteLen")?.as_u64()?,
    ))
}

/// A `userShell` item (SS3.9) as the row of the person's `!command`: the
/// command as submitted, its visible output, how it exited and how long it
/// took.
pub(crate) fn user_shell_row(item: &Value) -> Option<SessionEventKind> {
    let id = item.get("itemId").and_then(Value::as_str)?;
    let command = item
        .get("commandText")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let output = item
        .get("visibleOutput")
        .and_then(Value::as_str)
        .filter(|output| !output.is_empty())
        .map(|output| {
            let mut shown = tool_text::head_and_tail(output, tool_text::COMMAND_OUTPUT_LIMIT);
            shown.output_readable = stored_output(item).is_some();
            if let Some((_, stored)) = stored_output(item)
                && stored > output.len() as u64
            {
                shown.omitted_bytes =
                    Some(shown.omitted_bytes.unwrap_or(0) + (stored - output.len() as u64));
            }
            shown
        });
    let status = match item.get("status").and_then(Value::as_str) {
        Some("inProgress") | None => ToolCallStatus::InProgress,
        Some("completed") => ToolCallStatus::Completed,
        Some("cancelled" | "interrupted") => ToolCallStatus::Cancelled,
        Some(_) => ToolCallStatus::Failed,
    };
    let title = command
        .lines()
        .find(|line| !line.trim().is_empty())
        .map_or_else(
            || "shell".to_owned(),
            |line| tool_text::truncate_line(line.trim(), 240),
        );
    Some(SessionEventKind::ToolCall {
        tool_call_id: tool_call_id(id)?,
        title,
        status,
        kind: Some(ToolKind::Execute),
        detail: Some(ToolDetail::Command {
            command: tool_text::truncate_line(command, tool_text::TEXT_LIMIT),
            cwd: None,
            output,
            exit_code: item
                .get("exitCode")
                .and_then(Value::as_i64)
                .and_then(|code| i32::try_from(code).ok()),
            duration_ms: item.get("durationMs").and_then(Value::as_u64),
            description: None,
            git_operation: None,
        }),
    })
}

/// An `item/readOutput` page in Synchord's terms: text as it is, a binary
/// output as what it is rather than its bytes.
pub(crate) fn output_page(page: &Value) -> Result<synchord_protocol::ToolOutputPage, String> {
    let offset = page.get("offsetBytes").and_then(Value::as_u64).unwrap_or(0);
    let length = page
        .get("byteLen")
        .and_then(Value::as_u64)
        .ok_or("Muse Code sent an output page without its length.")?;
    let text = match page.get("encoding").and_then(Value::as_str) {
        Some("utf8") => page
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        _ => format!(
            "[{} bytes of {}, not text]",
            length,
            page.get("mediaType")
                .and_then(Value::as_str)
                .unwrap_or("binary data")
        ),
    };
    Ok(synchord_protocol::ToolOutputPage {
        text,
        next_offset: offset + length,
        end: page.get("eof").and_then(Value::as_bool) == Some(true) || length == 0,
    })
}

/// The id a Muse tool call has in Synchord: its item id, which is also its
/// task id (SS4.5.5), under a prefix of this adapter's.
pub(crate) fn tool_call_id(id: &str) -> Option<ToolCallId> {
    ToolCallId::parse(format!("muse-{id}")).ok()
}

/// The item -- and task -- id of one of this adapter's tool call ids.
pub(crate) fn task_id(tool_call_id: &ToolCallId) -> Option<&str> {
    tool_call_id.as_str().strip_prefix("muse-")
}

/// MSP's item status, open-ended: anything other than `inProgress` has ended,
/// and an ending it does not name is not claimed as a success. A subagent's
/// work ends before its item does: Muse Code 1.3.0 keeps the item
/// `inProgress` once its result is ready (`controlStatus: resultReady`), the
/// child waiting for a follow-up or a close -- a stopped one too, whose
/// result then carries `errorKind: "cancelled"`.
pub(crate) fn tool_status(item: &Value) -> ToolCallStatus {
    match item.get("status").and_then(Value::as_str) {
        Some("inProgress") | None => match item.get("controlStatus").and_then(Value::as_str) {
            Some("resultReady" | "closing" | "closed")
                if item.get("kind").and_then(Value::as_str) == Some("subagent") =>
            {
                match item.pointer("/result/errorKind").and_then(Value::as_str) {
                    None => ToolCallStatus::Completed,
                    Some(kind) if kind.contains("cancel") => ToolCallStatus::Cancelled,
                    Some(_) => ToolCallStatus::Failed,
                }
            }
            Some("recoveryPending" | "manualReconciliation")
                if item.get("kind").and_then(Value::as_str) == Some("subagent") =>
            {
                ToolCallStatus::Failed
            }
            _ => ToolCallStatus::InProgress,
        },
        Some("completed") => ToolCallStatus::Completed,
        Some("cancelled") => ToolCallStatus::Cancelled,
        _ => ToolCallStatus::Failed,
    }
}

/// What kind of work a Muse tool does, from its name.
pub(crate) fn tool_kind(name: &str) -> ToolKind {
    match name {
        "bash" | "shell" | "run_command" | "exec" => ToolKind::Execute,
        "write_file" | "edit_file" | "apply_patch" | "multi_edit" | "str_replace" => ToolKind::Edit,
        "read_file" | "read_files" | "view_file" | "ls" | "list_dir" | "list_directory" => {
            ToolKind::Read
        }
        "grep" | "glob" | "rg" | "search" | "find" | "web_search" => ToolKind::Search,
        "web_fetch" | "fetch" | "fetch_url" => ToolKind::Fetch,
        "task" | "subagent" | "spawn_agent" | "spawn_subagent" | "workflow" => ToolKind::Agent,
        // `subagent_spawn`, `subagent_wait` and the rest of Muse's family.
        name if name.starts_with("subagent_") => ToolKind::Agent,
        name if name.starts_with("mcp__") => ToolKind::Mcp,
        _ => ToolKind::Other,
    }
}

fn tool_view(
    name: &str,
    args: &Value,
    output: Option<ToolText>,
    failure: Option<&str>,
) -> (String, ToolKind, Option<ToolDetail>) {
    let text = |keys: &[&str]| {
        keys.iter().find_map(|key| {
            args.get(*key)
                .and_then(Value::as_str)
                .filter(|value| !value.trim().is_empty())
        })
    };
    let kind = tool_kind(name);
    // A failure's reason is what a reader needs; the output, if any, follows.
    let answer = match (failure, output) {
        (Some(reason), Some(output)) => Some(tool_text::head_and_tail(
            &format!("{reason}\n\n{}", output.text),
            tool_text::COMMAND_OUTPUT_LIMIT,
        )),
        (Some(reason), None) => Some(tool_text::head(reason, tool_text::TEXT_LIMIT)),
        (None, output) => output,
    };
    match kind {
        ToolKind::Execute => {
            let command = text(&["command", "cmd"]).unwrap_or_default();
            let title = command
                .lines()
                .find(|line| !line.trim().is_empty())
                .map_or_else(
                    || name.to_owned(),
                    |line| tool_text::truncate_line(line.trim(), 240),
                );
            (
                title,
                kind,
                Some(ToolDetail::Command {
                    command: tool_text::truncate_line(command, tool_text::TEXT_LIMIT),
                    description: tool_text::description(text(&["description"])),
                    cwd: text(&["cwd", "workdir", "working_directory"]).map(str::to_owned),
                    output: answer,
                    exit_code: None,
                    duration_ms: None,
                    git_operation: None,
                }),
            )
        }
        ToolKind::Edit => {
            let path = text(&["path", "file_path", "filePath", "target_file"]);
            let detail = match path {
                Some(path) => Some(ToolDetail::FileChanges {
                    changes: vec![ToolFileChange {
                        path: tool_text::truncate_line(path, tool_text::TEXT_LIMIT),
                        change: FileChangeKind::Modified,
                        move_path: None,
                        diff: None,
                    }],
                }),
                None => text_detail(args, answer),
            };
            (
                path.map_or_else(|| name.to_owned(), str::to_owned),
                kind,
                detail,
            )
        }
        ToolKind::Read => (
            text(&["path", "file_path", "filePath", "directory"])
                .map_or_else(|| name.to_owned(), str::to_owned),
            kind,
            text_detail(&Value::Null, answer),
        ),
        ToolKind::Search | ToolKind::Fetch => (
            text(&["pattern", "query", "url", "path"])
                .map_or_else(|| name.to_owned(), str::to_owned),
            kind,
            text_detail(args, answer),
        ),
        // Muse Code 1.4.1 reports its subagents only as these calls: the
        // spawn names the child's role and objective, and the answers are
        // JSON whose `summary` is what the child said.
        ToolKind::Agent => {
            let first = |text: &str| {
                text.lines()
                    .map(str::trim)
                    .find(|line| !line.is_empty())
                    .map(|line| tool_text::truncate_line(line, 240))
            };
            let goal = text(&["objective", "task", "prompt", "description"]).and_then(first);
            let title = match (text(&["role"]).and_then(first), goal) {
                (Some(role), Some(goal)) => format!("{role} · {goal}"),
                (role, goal) => role.or(goal).unwrap_or_else(|| name.replace('_', " ")),
            };
            let answer = answer.map(|output| {
                serde_json::from_str::<Value>(&output.text)
                    .ok()
                    .and_then(|value| {
                        value["summary"]
                            .as_str()
                            .filter(|summary| !summary.trim().is_empty())
                            .map(|summary| tool_text::head(summary.trim(), tool_text::TEXT_LIMIT))
                    })
                    .unwrap_or(output)
            });
            (title, kind, text_detail(args, answer))
        }
        // `mcp__server__tool`, as Claude Code names them too.
        ToolKind::Mcp => {
            let Some((server, tool)) = name
                .strip_prefix("mcp__")
                .and_then(|rest| rest.split_once("__"))
            else {
                return (name.replace('_', " "), kind, text_detail(args, answer));
            };
            let title = match crate::desktop_tools::DesktopTool::of_call(name) {
                Some(desktop) => desktop.call_title(args),
                None => format!("{server}: {tool}"),
            };
            (
                title,
                kind,
                Some(ToolDetail::Mcp {
                    server: server.to_owned(),
                    tool: tool.to_owned(),
                    arguments: tool_text::json_described(args, tool_text::TEXT_LIMIT)
                        .filter(|_| !args.is_null()),
                    result: answer.filter(|_| failure.is_none()),
                    error: failure.map(|reason| tool_text::truncate_line(reason, 2048)),
                    images: None,
                }),
            )
        }
        _ => (name.replace('_', " "), kind, text_detail(args, answer)),
    }
}

fn text_detail(args: &Value, output: Option<ToolText>) -> Option<ToolDetail> {
    let input = tool_text::json_described(args, tool_text::TEXT_LIMIT).filter(|_| !args.is_null());
    (input.is_some() || output.is_some()).then_some(ToolDetail::Text {
        input,
        output,
        images: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(method: &str, revision: u64, status: &str, extra: Value) -> (String, Value) {
        let mut item = json!({"itemId": "i1", "kind": "toolCall", "revision": revision,
            "status": status, "tool": "bash", "turnId": "t1",
            "args": "{\"command\":\"seq 1 20000 | tail -n 1\",\"description\":\"Run seq\"}"});
        for (key, value) in extra.as_object().unwrap() {
            item[key] = value.clone();
        }
        (method.to_owned(), json!({"item": item, "sessionId": "s"}))
    }

    #[test]
    fn a_command_streams_its_output_and_ends_with_the_items_own() {
        let mut stream = MspToolStream::default();
        let (method, params) = item("item/started", 1, "inProgress", json!({}));
        let Some(SessionEventKind::ToolCall {
            title,
            status,
            kind,
            detail: Some(ToolDetail::Command {
                command, output, ..
            }),
            ..
        }) = stream.apply(&method, &params)
        else {
            panic!("a running command");
        };
        assert_eq!(title, "seq 1 20000 | tail -n 1");
        assert_eq!(
            (status, kind),
            (ToolCallStatus::InProgress, Some(ToolKind::Execute))
        );
        assert_eq!(
            (command.as_str(), output),
            ("seq 1 20000 | tail -n 1", None)
        );

        let delta = json!({"itemId": "i1", "field": "output", "delta": "200"});
        assert_eq!(stream.apply("item/delta", &delta), None);
        let flushed = stream.flush();
        let [
            SessionEventKind::ToolCall {
                detail: Some(ToolDetail::Command { output, .. }),
                ..
            },
        ] = flushed.as_slice()
        else {
            panic!("one update: {flushed:?}");
        };
        assert_eq!(output.as_ref().unwrap().text, "200");
        assert!(stream.flush().is_empty(), "nothing new to send");

        let (method, params) = item(
            "item/completed",
            2,
            "completed",
            json!({"visibleOutput": "20000\n"}),
        );
        let Some(SessionEventKind::ToolCall {
            status,
            detail: Some(ToolDetail::Command { output, .. }),
            ..
        }) = stream.apply(&method, &params)
        else {
            panic!("a finished command");
        };
        assert_eq!(status, ToolCallStatus::Completed);
        assert_eq!(output.unwrap().text, "20000\n");
        // An older revision arriving late changes nothing.
        let (method, params) = item("item/updated", 1, "inProgress", json!({}));
        assert_eq!(stream.apply(&method, &params), None);
        assert!(stream.finish(false).0.is_empty(), "it already ended");
    }

    #[test]
    fn an_edit_names_its_file_and_a_failure_says_why() {
        let mut stream = MspToolStream::default();
        let (method, mut params) = item(
            "item/completed",
            2,
            "failed",
            json!({"failureReason": "write denied"}),
        );
        params["item"]["tool"] = json!("write_file");
        params["item"]["args"] = json!("{\"content\":\"hi\",\"path\":\"hello.txt\"}");
        let Some(SessionEventKind::ToolCall {
            title,
            status,
            kind,
            detail,
            ..
        }) = stream.apply(&method, &params)
        else {
            panic!("an edit");
        };
        assert_eq!(
            (title.as_str(), status, kind),
            ("hello.txt", ToolCallStatus::Failed, Some(ToolKind::Edit))
        );
        let Some(ToolDetail::FileChanges { changes }) = detail else {
            panic!("a file change");
        };
        assert_eq!(
            (changes[0].path.as_str(), changes[0].diff.as_ref()),
            ("hello.txt", None)
        );

        let (method, mut params) = item("item/started", 1, "inProgress", json!({}));
        params["item"]["itemId"] = json!("i2");
        params["item"]["tool"] = json!("write_todos");
        params["item"]["args"] = json!("{\"todos\":[\"a\"]}");
        let Some(SessionEventKind::ToolCall {
            title,
            kind,
            detail,
            ..
        }) = stream.apply(&method, &params)
        else {
            panic!("another tool");
        };
        assert_eq!(
            (title.as_str(), kind),
            ("write todos", Some(ToolKind::Other))
        );
        assert!(matches!(
            detail,
            Some(ToolDetail::Text { input: Some(_), .. })
        ));
        let (finished, _) = stream.finish(true);
        assert!(matches!(
            finished.as_slice(),
            [SessionEventKind::ToolCall {
                status: ToolCallStatus::Cancelled,
                ..
            }]
        ));
    }

    /// Muse Code 1.3.0, 2026-09-26: `task/background` flips a running `bash`
    /// item with `item/updated` (`background: true`); the turn ends while it
    /// runs, and its `item/completed` arrives afterwards.
    #[test]
    fn a_tool_sent_to_the_background_outlives_its_turn() {
        let mut stream = MspToolStream::default();
        let (method, params) = item("item/started", 1, "inProgress", json!({}));
        stream.apply(&method, &params);
        let (method, params) = item(
            "item/updated",
            2,
            "inProgress",
            json!({"background": true, "backgroundInitiator": "user"}),
        );
        assert!(matches!(
            stream.apply(&method, &params),
            Some(SessionEventKind::ToolCall {
                status: ToolCallStatus::InProgress,
                ..
            })
        ));
        let (closed, mut kept) = stream.finish(false);
        assert!(closed.is_empty(), "not failed at the turn's end");
        assert!(kept.follows("i1") && kept.running());
        let (method, params) = item(
            "item/completed",
            3,
            "completed",
            json!({"background": true, "visibleOutput": "finished-one\n"}),
        );
        let Some(SessionEventKind::ToolCall {
            status,
            detail:
                Some(ToolDetail::Command {
                    output: Some(output),
                    ..
                }),
            ..
        }) = kept.apply(&method, &params)
        else {
            panic!("its end");
        };
        assert_eq!(status, ToolCallStatus::Completed);
        assert_eq!(output.text, "finished-one\n");
        assert!(!kept.running());
        assert_eq!(
            task_id(&tool_call_id("i1").unwrap()),
            Some("i1"),
            "a tool's id names its task"
        );
    }

    /// Muse Code 1.3.0 keeps a subagent's item `inProgress` once its result
    /// is ready: its row is done then, not left running.
    #[test]
    fn a_subagent_row_ends_when_its_result_is_ready() {
        let mut stream = MspToolStream::default();
        let subagent = |revision: u64, control: &str| {
            json!({"item": {"itemId": "s1", "kind": "subagent", "revision": revision,
                "status": "inProgress", "controlStatus": control, "role": "responder",
                "objective": "Reply PONG", "subagentId": "subagent-1", "turnId": "t1",
                "result": {"summary": "PONG", "text": "PONG"}}})
        };
        let Some(SessionEventKind::ToolCall {
            status,
            kind,
            title,
            ..
        }) = stream.apply("item/started", &subagent(1, "running"))
        else {
            panic!("a subagent row");
        };
        assert_eq!(
            (status, kind, title.as_str()),
            (
                ToolCallStatus::InProgress,
                Some(ToolKind::Agent),
                "responder: Reply PONG"
            )
        );
        let Some(SessionEventKind::ToolCall { status, .. }) =
            stream.apply("item/updated", &subagent(2, "resultReady"))
        else {
            panic!("its result");
        };
        assert_eq!(status, ToolCallStatus::Completed);
        let (closed, kept) = stream.finish(false);
        assert!(closed.is_empty() && !kept.running());
        assert_eq!(tool_kind("subagent_spawn"), ToolKind::Agent);
        assert_eq!(tool_kind("subagent_wait"), ToolKind::Agent);
        assert_eq!(tool_kind("workflow"), ToolKind::Agent);
    }

    #[test]
    fn items_that_are_not_tools_are_left_to_the_text_stream() {
        let mut stream = MspToolStream::default();
        let params = json!({"item": {"itemId": "m", "kind": "agentMessage", "revision": 1,
            "status": "inProgress", "text": ""}});
        assert_eq!(stream.apply("item/started", &params), None);
        assert_eq!(
            stream.apply(
                "item/delta",
                &json!({"itemId": "m", "field": "text", "delta": "x"})
            ),
            None
        );
    }

    #[test]
    fn a_subagent_call_is_named_by_its_role_and_says_what_the_child_answered() {
        let (title, kind, _) = tool_view(
            "subagent_spawn",
            &json!({"command_id": "c1", "objective": "Reply with exactly the word PEAR.\nNothing else.", "role": "pear-responder"}),
            None,
            None,
        );
        assert_eq!(
            (title.as_str(), kind),
            (
                "pear-responder · Reply with exactly the word PEAR.",
                ToolKind::Agent
            )
        );
        let waited = tool_text::head(
            r#"{"status":"ready","subagent_id":"s1","summary":"PEAR","evidence_refs":["/x/session.jsonl"]}"#,
            tool_text::TEXT_LIMIT,
        );
        let (title, _, detail) = tool_view(
            "subagent_wait",
            &json!({"command_id": "c2", "subagent_id": "s1"}),
            Some(waited),
            None,
        );
        assert_eq!(title, "subagent wait");
        let Some(ToolDetail::Text {
            output: Some(output),
            ..
        }) = detail
        else {
            panic!("the child's answer");
        };
        assert_eq!(output.text, "PEAR");
    }

    #[test]
    fn an_mcp_call_names_its_server_and_the_browser_its_action() {
        let (title, kind, detail) = tool_view(
            "mcp__docs__search",
            &json!({"query": "rivers"}),
            Some(tool_text::head("3 results", tool_text::TEXT_LIMIT)),
            None,
        );
        assert_eq!((title.as_str(), kind), ("docs: search", ToolKind::Mcp));
        let Some(ToolDetail::Mcp {
            server,
            tool,
            result: Some(result),
            error: None,
            ..
        }) = detail
        else {
            panic!("an MCP call: {detail:?}");
        };
        assert_eq!(
            (server.as_str(), tool.as_str(), result.text.as_str()),
            ("docs", "search", "3 results")
        );
        let (title, _, _) = tool_view(
            "mcp__synchord_browser__synchord_browser",
            &json!({"action": "inspect"}),
            None,
            Some("Denied"),
        );
        assert_eq!(title, "synchord_browser: inspect");
    }
}
