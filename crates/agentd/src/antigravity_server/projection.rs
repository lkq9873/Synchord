//! Explicit public step projections. Never expose raw thinking, signatures,
//! account metadata, opaque protobuf payloads or arbitrary external output URIs.
use std::{
    collections::BTreeMap,
    io::Read,
    path::{Path, PathBuf},
};

use serde_json::Value;
use synchord_protocol::{
    FileChangeKind, GeneratedMediaKind, SessionEventKind, ToolCallId, ToolCallStatus, ToolDetail,
    ToolFileChange, ToolImage, ToolImageUnavailableReason, ToolKind, ToolText,
};

use super::progress::{self, Progress};
use crate::tool_images::ToolImageStore;

const MAX_TEXT: usize = 256 * 1024;
const MAX_STEPS: usize = 4096;
const MAX_PROMPT: usize = 2_000;

/// What a conversation made for the person to see, and where it is read
/// from: the server keeps a generated picture and a document (a plan, a
/// walkthrough) as files in that conversation's own folder and names them
/// by `file://` URI. Nothing outside that folder is read.
pub(super) struct Outputs {
    pub(super) folder: PathBuf,
    pub(super) images: ToolImageStore,
}

#[derive(Default)]
pub(super) struct Projection {
    pub(super) steps: BTreeMap<u32, Value>,
    text: String,
    thought: String,
    /// The error each step has already told the user, so a later revision of
    /// the same step does not tell it again.
    told: BTreeMap<u32, String>,
    outputs: Option<Outputs>,
    /// The picture kept for a step, copied once.
    pictures: BTreeMap<u32, ToolImage>,
    /// The document a step wrote, read once: as that step left it.
    documents: BTreeMap<u32, Option<ToolText>>,
    /// The turn's plan, from Antigravity's own progress list and focus line.
    plan: progress::Plan,
}

impl Projection {
    /// A projection that shows the conversation's own pictures and documents.
    pub(super) fn reading(outputs: Outputs) -> Self {
        Self {
            outputs: Some(outputs),
            ..Self::default()
        }
    }

    /// Puts into a finished row what the server kept for it.
    fn with_outputs(
        &mut self,
        index: u32,
        step: &Value,
        mut event: SessionEventKind,
    ) -> SessionEventKind {
        let (Some(outputs), SessionEventKind::ToolCall { status, detail, .. }) =
            (&self.outputs, &mut event)
        else {
            return event;
        };
        if *status != ToolCallStatus::Completed {
            return event;
        }
        match detail {
            Some(ToolDetail::GeneratedMedia { images, .. }) => {
                let picture = self
                    .pictures
                    .entry(index)
                    .or_insert_with(|| picture(step, outputs));
                *images = Some(vec![picture.clone()]);
            }
            Some(ToolDetail::Artifact { content, .. }) => {
                *content = self
                    .documents
                    .entry(index)
                    .or_insert_with(|| document(step, outputs))
                    .clone();
            }
            _ => {}
        }
        event
    }

    pub(super) fn update(
        &mut self,
        cascade: &str,
        start: u32,
        indices: &[Value],
        steps: &[Value],
    ) -> Result<Vec<SessionEventKind>, String> {
        if indices.len() != steps.len() || steps.len() > MAX_STEPS {
            return Err("Invalid Antigravity step update".into());
        }
        let mut events = Vec::new();
        for (index, step) in indices.iter().zip(steps) {
            let index = index
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or("Invalid Antigravity step index")?;
            if index < start {
                continue;
            }
            if self.steps.get(&index) == Some(step) {
                continue;
            }
            if self.steps.len() >= MAX_STEPS && !self.steps.contains_key(&index) {
                return Err("Antigravity step capacity reached".into());
            }
            // Antigravity's own progress list and focus line: the turn's
            // plan, not rows of their own (progress.rs).
            if let Some(said) = progress_of(step) {
                events.extend(said.and_then(|said| self.plan.take(said)));
                self.steps.insert(index, step.clone());
                continue;
            }
            let tool =
                tool_event(cascade, index, step).map(|event| self.with_outputs(index, step, event));
            // A failed tool says so in its own row, which the model reads and
            // goes on from. Any other error is said to the user, once.
            if let Some(text) = user_error(step, tool.is_some())
                && self.told.get(&index) != Some(&text)
            {
                self.told.insert(index, text.clone());
                events.push(SessionEventKind::Notice {
                    level: synchord_protocol::NoticeLevel::Warning,
                    text,
                });
            }
            events.extend(tool);
            self.steps.insert(index, step.clone());
        }
        let text = self
            .steps
            .values()
            .filter_map(|s| s.get("plannerResponse"))
            .filter_map(|p| {
                p["modifiedResponse"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .or_else(|| p["response"].as_str())
            })
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        let thought = self
            .steps
            .values()
            .filter_map(|s| s.get("plannerResponse"))
            .filter(|p| p["thinkingRedacted"].as_bool() != Some(true))
            .filter_map(|p| p["thinking"].as_str())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        if text.len() > 4 * 1024 * 1024 || thought.len() > 4 * 1024 * 1024 {
            return Err("Antigravity turn text capacity reached".into());
        }
        if text != self.text {
            events.push(if let Some(delta) = text.strip_prefix(&self.text) {
                SessionEventKind::AgentMessageChunk { text: delta.into() }
            } else {
                SessionEventKind::AgentMessageSnapshot { text: text.clone() }
            });
            self.text = text;
        }
        if thought != self.thought {
            events.push(if let Some(delta) = thought.strip_prefix(&self.thought) {
                SessionEventKind::AgentThoughtChunk { text: delta.into() }
            } else {
                SessionEventKind::AgentThoughtSnapshot {
                    text: thought.clone(),
                }
            });
            self.thought = thought;
        }
        Ok(events)
    }

    /// Whether the run stopped on an error. One anywhere else is a step the
    /// model went on from: a file that was not there, a command that failed.
    /// Measured on 2.19.1: a run the server could not carry out ends on an
    /// error message whose own status is DONE, so the status is not asked
    /// alone, and the server names no termination reason for it.
    pub(super) fn ended_in_error(&self) -> bool {
        self.steps.values().next_back().is_some_and(|step| {
            matches!(
                step["status"].as_str(),
                Some("CORTEX_STEP_STATUS_ERROR" | "CORTEX_STEP_STATUS_INVALID")
            ) || error_message(step).is_some()
        })
    }
    /// One past the last step this turn has shown.
    pub(super) fn end(&self) -> u32 {
        self.steps
            .keys()
            .next_back()
            .map_or(0, |last| last.saturating_add(1))
    }

    /// Whether a tool of this turn has not ended yet.
    pub(super) fn running(&self, cascade: &str) -> bool {
        self.steps.iter().any(|(index, step)| {
            !terminal(step["status"].as_str().unwrap_or(""))
                && tool_event(cascade, *index, step).is_some()
        })
    }

    pub(super) fn interrupted_tools(
        &self,
        cascade: &str,
        status: ToolCallStatus,
    ) -> Vec<SessionEventKind> {
        self.steps
            .iter()
            .filter(|(_, s)| !terminal(s["status"].as_str().unwrap_or("")))
            .filter_map(|(i, s)| tool_event(cascade, *i, s))
            .map(|mut event| {
                if let SessionEventKind::ToolCall { status: value, .. } = &mut event {
                    *value = status.clone();
                }
                event
            })
            .collect()
    }
}

pub(super) fn terminal(status: &str) -> bool {
    matches!(
        status,
        "CORTEX_STEP_STATUS_DONE"
            | "CORTEX_STEP_STATUS_CANCELED"
            | "CORTEX_STEP_STATUS_ERROR"
            | "CORTEX_STEP_STATUS_INTERRUPTED"
            | "CORTEX_STEP_STATUS_INVALID"
            | "CORTEX_STEP_STATUS_CLEARED"
    )
}

/// The server's own sentence for what a tool step does ("View input file").
pub(super) fn summary(step: &Value) -> Option<&str> {
    step.pointer("/metadata/toolSummary")
        .or_else(|| step.pointer("/generic/args/toolSummary"))
        .or_else(|| step.pointer("/metadata/toolAction"))
        .or_else(|| step.pointer("/generic/args/toolAction"))
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
}

/// Why a step failed, in the server's short words.
pub(super) fn step_error(step: &Value) -> Option<&str> {
    step.pointer("/error/shortError")
        .or_else(|| step.pointer("/error/userErrorMessage"))
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
}

/// An error message step meant for the user, as one line.
fn error_message(step: &Value) -> Option<String> {
    let message = step.get("errorMessage")?;
    let part = |name: &str| {
        message
            .pointer(&format!("/error/{name}"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
    };
    let (user, short) = (part("userErrorMessage"), part("shortError"));
    if message["shouldShowUser"].as_bool() != Some(true) && user.is_none() {
        return None;
    }
    let text = match (user, short) {
        (Some(user), Some(short)) if user != short => {
            format!("{} ({short})", user.trim_end_matches('.'))
        }
        (Some(text), _) | (None, Some(text)) => text.to_owned(),
        (None, None) => "Antigravity reported an error".to_owned(),
    };
    Some(text.chars().take(4096).collect())
}

/// What the user is told about a step's error outside a tool's own row.
fn user_error(step: &Value, tool: bool) -> Option<String> {
    if let Some(text) = error_message(step) {
        return Some(text);
    }
    let failed = matches!(
        step["status"].as_str(),
        Some("CORTEX_STEP_STATUS_ERROR" | "CORTEX_STEP_STATUS_INVALID")
    );
    (failed && !tool).then(|| {
        step_error(step)
            .unwrap_or("Antigravity reported a failed step")
            .chars()
            .take(4096)
            .collect()
    })
}

/// What a step of Antigravity's progress list or focus line says, if the
/// step is one of those two calls: `Some(None)` while its arguments are not
/// whole yet.
fn progress_of(step: &Value) -> Option<Option<Progress>> {
    let call = step.pointer("/metadata/toolCall")?;
    let name = call["name"]
        .as_str()
        .filter(|name| progress::is_progress(name))?;
    let arguments = call["arguments"]
        .as_str()
        .or_else(|| call["argumentsJson"].as_str())
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .unwrap_or_else(|| step.pointer("/generic/args").cloned().unwrap_or_default());
    Some(progress::read(name, &arguments))
}

pub(super) fn tool_event(cascade: &str, index: u32, step: &Value) -> Option<SessionEventKind> {
    // The progress list and the focus line are the turn's plan, not tools.
    if progress_of(step).is_some() {
        return None;
    }
    let failure = step_error(step).map(text);
    let status = match step["status"].as_str().unwrap_or("") {
        "CORTEX_STEP_STATUS_DONE" => ToolCallStatus::Completed,
        "CORTEX_STEP_STATUS_CANCELED"
        | "CORTEX_STEP_STATUS_INTERRUPTED"
        | "CORTEX_STEP_STATUS_CLEARED" => ToolCallStatus::Cancelled,
        "CORTEX_STEP_STATUS_ERROR" | "CORTEX_STEP_STATUS_INVALID" => ToolCallStatus::Failed,
        "CORTEX_STEP_STATUS_PENDING"
        | "CORTEX_STEP_STATUS_QUEUED"
        | "CORTEX_STEP_STATUS_WAITING" => ToolCallStatus::Pending,
        _ => ToolCallStatus::InProgress,
    };
    let (title, kind, detail) = if let Some(command) = step.get("runCommand") {
        let line = command["commandLine"]
            .as_str()
            .or_else(|| command["command"].as_str())
            .unwrap_or("Antigravity command");
        let output = command
            .pointer("/combinedOutput/full")
            .or_else(|| command.pointer("/combinedOutputSnapshot/full"))
            .and_then(Value::as_str)
            .or_else(|| command["stdout"].as_str());
        (
            line.to_owned(),
            ToolKind::Execute,
            Some(ToolDetail::Command {
                command: line.into(),
                description: crate::tool_text::description(summary(step)),
                cwd: command["cwd"].as_str().map(str::to_owned),
                output: output.map(text).or(failure),
                exit_code: command["exitCode"]
                    .as_i64()
                    .and_then(|n| i32::try_from(n).ok()),
                duration_ms: None,
                git_operation: None,
            }),
        )
    } else if let Some(generic) = step.get("generic") {
        let call = step.pointer("/metadata/toolCall");
        let name = call
            .and_then(|c| c["name"].as_str())
            .unwrap_or("Antigravity tool");
        let mut args = call
            .and_then(|c| {
                c["arguments"]
                    .as_str()
                    .or_else(|| c["argumentsJson"].as_str())
            })
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .unwrap_or_else(|| generic["args"].clone());
        // The server's two sentences about the call are its title, not input.
        let described = summary(step)
            .or_else(|| args["toolSummary"].as_str())
            .or_else(|| args["toolAction"].as_str())
            .filter(|text| !text.trim().is_empty())
            .map(str::to_owned);
        if let Some(args) = args.as_object_mut() {
            args.remove("toolSummary");
            args.remove("toolAction");
        }
        let output = generic.pointer("/result/result").and_then(Value::as_str);
        let path = args["Path"]
            .as_str()
            .or_else(|| args["TargetFile"].as_str())
            .or_else(|| args["AbsolutePath"].as_str())
            .map(|s| serde_json::from_str::<String>(s).unwrap_or_else(|_| s.into()));
        if name == "generate_image" {
            (
                described.unwrap_or_else(|| "Generate image".into()),
                ToolKind::Other,
                Some(ToolDetail::GeneratedMedia {
                    media: GeneratedMediaKind::Image,
                    prompt: args["Prompt"].as_str().map(prompt),
                    path: None,
                    images: None,
                }),
            )
        } else if name == "run_command"
            && let Some(line) = args["CommandLine"].as_str()
        {
            // A command waiting to run (and to be approved) reads as one.
            (
                line.to_owned(),
                ToolKind::Execute,
                Some(ToolDetail::Command {
                    command: line.into(),
                    description: crate::tool_text::description(described.as_deref()),
                    cwd: args["Cwd"].as_str().map(str::to_owned),
                    output: output.map(text).or(failure),
                    exit_code: None,
                    duration_ms: None,
                    git_operation: None,
                }),
            )
        } else if matches!(
            name,
            "write_to_file"
                | "replace_file_content"
                | "multi_replace_file_content"
                | "write_file"
                | "edit_file"
        ) && let Some(path) = path
        {
            let diff = if let Some(content) = args["Content"]
                .as_str()
                .or_else(|| args["CodeContent"].as_str())
            {
                Some(crate::file_diffs::from_text(
                    &path,
                    &FileChangeKind::Modified,
                    "",
                    content,
                ))
            } else if let (Some(target), Some(replacement)) = (
                args["Target"]
                    .as_str()
                    .or_else(|| args["TargetContent"].as_str()),
                args["Replacement"]
                    .as_str()
                    .or_else(|| args["ReplacementContent"].as_str()),
            ) {
                Some(crate::file_diffs::from_text(
                    &path,
                    &FileChangeKind::Modified,
                    target,
                    replacement,
                ))
            } else {
                None
            };
            (
                name.into(),
                ToolKind::Edit,
                Some(ToolDetail::FileChanges {
                    changes: vec![ToolFileChange {
                        path,
                        change: FileChangeKind::Modified,
                        move_path: None,
                        diff,
                    }],
                }),
            )
        } else if let Some(tool) = crate::desktop_tools::DesktopTool::of_call(name) {
            (
                tool.call_title(&args),
                ToolKind::Mcp,
                Some(ToolDetail::Mcp {
                    server: tool.name().into(),
                    tool: tool.name().into(),
                    arguments: crate::tool_text::json_described(&args, 16 * 1024),
                    result: output.map(text),
                    error: step_error(step).map(|e| e.chars().take(4096).collect()),
                    images: None,
                }),
            )
        } else if name == crate::team::TOOL {
            (
                described.unwrap_or_else(|| name.into()),
                ToolKind::Mcp,
                Some(ToolDetail::Mcp {
                    server: crate::team::TOOL.into(),
                    tool: crate::team::TOOL.into(),
                    arguments: crate::tool_text::json_described(&args, 16 * 1024),
                    result: output.map(text),
                    error: step_error(step).map(|e| e.chars().take(4096).collect()),
                    images: None,
                }),
            )
        } else {
            let kind = match name {
                "view_file" | "read_file" | "list_dir" | "view_code_item" => ToolKind::Read,
                "grep_search" | "find_by_name" | "code_search" => ToolKind::Search,
                "search_web" | "read_url_content" => ToolKind::Fetch,
                "run_command" | "command_status" | "send_command_input" => ToolKind::Execute,
                "invoke_subagent" | "browser_subagent" | "define_subagent" | "manage_subagents"
                | "swarm" | "run_workflow" => ToolKind::Agent,
                _ => ToolKind::Other,
            };
            (
                described.unwrap_or_else(|| name.into()),
                kind,
                Some(ToolDetail::Text {
                    input: serde_json::to_string(&args).ok().map(|s| text(&s)),
                    output: output.map(text).or(failure),
                    images: None,
                }),
            )
        }
    } else if let Some(image) = step.get("generateImage") {
        (
            summary(step).unwrap_or("Generate image").to_owned(),
            ToolKind::Other,
            Some(ToolDetail::GeneratedMedia {
                media: GeneratedMediaKind::Image,
                prompt: image["prompt"].as_str().map(prompt),
                path: picture_uri(step).map(display_path),
                images: None,
            }),
        )
    } else if let Some(file) = step.get("viewFile") {
        let path = file["absolutePathUri"]
            .as_str()
            .map(display_path)
            .unwrap_or_default();
        (
            summary(step).map_or_else(
                || {
                    if path.is_empty() {
                        "Read file".into()
                    } else {
                        path.clone()
                    }
                },
                str::to_owned,
            ),
            ToolKind::Read,
            Some(ToolDetail::Text {
                input: Some(text(&path)),
                output: file["content"].as_str().map(text).or(failure),
                images: None,
            }),
        )
    } else if let Some(action) = step.get("codeAction") {
        let edit = action.pointer("/actionResult/edit");
        let path = edit
            .and_then(|e| e["absoluteUri"].as_str())
            .or_else(|| {
                action
                    .pointer("/actionSpec/createFile/path/absoluteUri")
                    .and_then(Value::as_str)
            })
            .or_else(|| {
                action
                    .pointer("/actionSpec/sed/path/absoluteUri")
                    .and_then(Value::as_str)
            });
        let changes = path
            .into_iter()
            .map(|path| ToolFileChange {
                path: display_path(path),
                change: if edit.and_then(|e| e["createFile"].as_bool()) == Some(true) {
                    FileChangeKind::Added
                } else {
                    FileChangeKind::Modified
                },
                move_path: None,
                diff: None,
            })
            .collect();
        let title = action["description"].as_str().unwrap_or("Edit file");
        // A document for the person, not a file of the workspace: the plan
        // to be approved, the walkthrough of what was done. The conversation's
        // own working files in its artifact folder (`scratch/`, the server's
        // `.system_generated/`) are the Agent's, not the person's: they show
        // as the file edits they are, as a copy of the folder leaves them out
        // (artifacts.rs).
        if let (true, Some(path)) = (
            action["isArtifactFile"] == true
                && action.pointer("/artifactMetadata/userFacing") != Some(&Value::Bool(false))
                && !path.is_some_and(in_working_folder),
            path,
        ) {
            let shown = display_path(path);
            (
                title.into(),
                ToolKind::Edit,
                Some(ToolDetail::Artifact {
                    name: shown.rsplit(['/', '\\']).next().unwrap_or(&shown).into(),
                    summary: action
                        .pointer("/artifactMetadata/summary")
                        .and_then(Value::as_str)
                        .filter(|summary| !summary.trim().is_empty())
                        .map(prompt),
                    path: Some(shown.clone()),
                    content: None,
                    review: action.pointer("/artifactMetadata/requestFeedback")
                        == Some(&Value::Bool(true)),
                }),
            )
        } else {
            (
                title.into(),
                ToolKind::Edit,
                Some(ToolDetail::FileChanges { changes }),
            )
        }
    } else if let Some(call) = step.get("mcpTool") {
        let tool_name = call
            .pointer("/toolCall/name")
            .and_then(Value::as_str)
            .unwrap_or("tool");
        let raw_args = call.pointer("/toolCall/arguments").and_then(Value::as_str);
        let parsed_args = raw_args.and_then(|s| serde_json::from_str::<Value>(s).ok());
        if let Some(tool) = crate::desktop_tools::DesktopTool::of_call(tool_name) {
            let args_value = parsed_args.as_ref().unwrap_or(&Value::Null);
            (
                tool.call_title(args_value),
                ToolKind::Mcp,
                Some(ToolDetail::Mcp {
                    server: tool.name().into(),
                    tool: tool.name().into(),
                    arguments: raw_args.map(text),
                    result: call["resultString"].as_str().map(text),
                    error: step_error(step).map(|error| error.chars().take(4096).collect()),
                    images: None,
                }),
            )
        } else if tool_name == crate::team::TOOL {
            (
                crate::team::TOOL.into(),
                ToolKind::Mcp,
                Some(ToolDetail::Mcp {
                    server: crate::team::TOOL.into(),
                    tool: crate::team::TOOL.into(),
                    arguments: raw_args.map(text),
                    result: call["resultString"].as_str().map(text),
                    error: step_error(step).map(|error| error.chars().take(4096).collect()),
                    images: None,
                }),
            )
        } else {
            (
                "MCP tool".into(),
                ToolKind::Mcp,
                Some(ToolDetail::Mcp {
                    server: call["serverName"]
                        .as_str()
                        .unwrap_or("Antigravity MCP")
                        .into(),
                    tool: tool_name.into(),
                    arguments: raw_args.map(text),
                    result: call["resultString"].as_str().map(text),
                    error: step_error(step).map(|error| error.chars().take(4096).collect()),
                    images: None,
                }),
            )
        }
    } else {
        let known = [
            ("grepSearch", ToolKind::Search),
            ("find", ToolKind::Search),
            ("codeSearch", ToolKind::Search),
            ("listDirectory", ToolKind::Read),
            ("viewCodeItem", ToolKind::Read),
            ("viewFileOutline", ToolKind::Read),
            ("invokeSubagent", ToolKind::Agent),
            ("browserSubagent", ToolKind::Agent),
            ("readUrlContent", ToolKind::Fetch),
            ("searchWeb", ToolKind::Fetch),
            ("commandStatus", ToolKind::Execute),
            ("sendCommandInput", ToolKind::Execute),
            ("wait", ToolKind::Other),
        ]
        .into_iter()
        .find(|(field, _)| step.get(field).is_some());
        // The server runs many more tools than have a shape here. Each still
        // gets its row, under the server's own summary: a step shown while
        // it was proposed must also be seen to finish.
        let tool = (step.pointer("/metadata/toolSource").is_some()
            || step.pointer("/metadata/toolCall/name").is_some())
            && !["plannerResponse", "userInput", "errorMessage"]
                .iter()
                .any(|field| step.get(field).is_some());
        let (field, kind) = match known {
            Some(known) => known,
            None if tool => ("", ToolKind::Other),
            None => return None,
        };
        let output = step
            .get(field)
            .and_then(|payload| payload["output"].as_str())
            .map(text)
            .or(failure);
        // Who was delegated to and what they were told: the subagent works
        // in a conversation of its own, and its word comes back later.
        let delegated = delegation(step);
        (
            summary(step)
                .map(str::to_owned)
                .unwrap_or_else(|| step_name(step, field)),
            kind,
            (delegated.is_some() || output.is_some()).then(|| ToolDetail::Text {
                input: delegated.as_deref().map(text),
                output,
                images: None,
            }),
        )
    };
    Some(SessionEventKind::ToolCall {
        tool_call_id: ToolCallId::parse(format!("antigravity-{cascade}-step-{index}")).unwrap(),
        title: title.chars().take(4096).collect(),
        status,
        kind: Some(kind),
        detail,
    })
}

/// A step with no summary of its own: its field, or its type, in words.
fn step_name(step: &Value, field: &str) -> String {
    if !field.is_empty() {
        return field.to_owned();
    }
    step["type"]
        .as_str()
        .and_then(|kind| kind.strip_prefix("CORTEX_STEP_TYPE_"))
        .map(|kind| kind.to_ascii_lowercase())
        .unwrap_or_else(|| "Antigravity tool".to_owned())
}

pub(super) fn display_path(value: &str) -> String {
    super::policy::uri_path(value).unwrap_or_else(|| value.into())
}

/// Whether a file of a conversation's artifact folder is in its working
/// folders (`brain/<conversation>/scratch/...`, `.../.system_generated/...`):
/// scripts and logs the Agent keeps for itself (an Antigravity
/// conversation showed five probe scripts there as documents, open).
fn in_working_folder(uri: &str) -> bool {
    let shown = display_path(uri);
    let parts: Vec<&str> = shown.split(['/', '\\']).collect();
    parts
        .windows(3)
        .any(|run| run[0] == "brain" && matches!(run[2], "scratch" | ".system_generated"))
}

fn prompt(value: &str) -> String {
    crate::tool_text::truncate_line(value, MAX_PROMPT)
}

/// The subagents a step started, each with its kind, its role and the task
/// it was given.
fn delegation(step: &Value) -> Option<String> {
    let subagents = step.pointer("/invokeSubagent/subagents")?.as_array()?;
    let told: Vec<String> = subagents
        .iter()
        .take(8)
        .map(|subagent| {
            let kind = subagent["typeName"].as_str().unwrap_or("Subagent");
            let name = match subagent["role"].as_str() {
                Some(role) if !role.is_empty() && role != kind => format!("{kind} ({role})"),
                _ => kind.to_owned(),
            };
            match subagent["initialPrompt"].as_str().map(str::trim) {
                Some(task) if !task.is_empty() => format!("{name}\n{task}"),
                _ => name,
            }
        })
        .collect();
    (!told.is_empty()).then(|| told.join("\n\n"))
}

/// Where the server says it kept a generated picture.
fn picture_uri(step: &Value) -> Option<&str> {
    step.pointer("/generateImage/generatedMedia/uri")
        .or_else(|| step.pointer("/generateImage/generatedImage/uri"))
        .and_then(Value::as_str)
        .filter(|uri| !uri.is_empty())
}

/// The file a `file://` URI names when it lies in the conversation's own
/// folder; a URI that names anything else is not followed.
fn own_file(uri: &str, folder: &Path) -> Option<PathBuf> {
    let path = PathBuf::from(super::policy::uri_path(uri)?);
    super::artifacts::resolve(&path, folder)
}

/// The picture a finished step generated, as Synchord keeps it. Measured on
/// 2.19.1: the bytes are not in the step, which names the file instead.
fn picture(step: &Value, outputs: &Outputs) -> ToolImage {
    let media = step.pointer("/generateImage/generatedMedia");
    let inline = media
        .and_then(|media| Some((media["mimeType"].as_str()?, media["inlineData"].as_str()?)))
        .filter(|(_, data)| !data.is_empty());
    let kept = match inline {
        Some((mime, data)) => outputs.images.save(mime, data),
        None => picture_uri(step)
            .and_then(|uri| own_file(uri, &outputs.folder))
            .ok_or(ToolImageUnavailableReason::InvalidData)
            .and_then(|path| outputs.images.save_file(&path)),
    };
    kept.unwrap_or_else(|reason| ToolImage::Unavailable { reason, count: 1 })
}

/// The document a finished step wrote, as it stands now: the step names the
/// file and carries no text.
fn document(step: &Value, outputs: &Outputs) -> Option<ToolText> {
    let uri = step
        .pointer("/codeAction/actionResult/edit/absoluteUri")
        .or_else(|| step.pointer("/codeAction/actionSpec/createFile/path/absoluteUri"))
        .and_then(Value::as_str)?;
    let path = own_file(uri, &outputs.folder)?;
    let file = std::fs::File::open(path).ok()?;
    let length = file.metadata().ok().filter(|meta| meta.is_file())?.len();
    let mut bytes = Vec::new();
    file.take(MAX_TEXT as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    let mut shown = text(&String::from_utf8_lossy(&bytes));
    if length > bytes.len() as u64 {
        shown.omitted_bytes =
            Some(shown.omitted_bytes.unwrap_or(0) + (length - bytes.len() as u64));
    }
    Some(shown)
}

fn text(value: &str) -> ToolText {
    let mut end = value.len().min(MAX_TEXT);
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    ToolText {
        text: value[..end].into(),
        output_readable: false,
        omitted_bytes: (end < value.len()).then_some((value.len() - end) as u64),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use synchord_protocol::{PlanEntry, PlanEntryStatus};

    /// Antigravity 2.34.0's progress list and focus line in the shapes one
    /// cascade sent them: the turn's plan, and no rows.
    #[test]
    fn the_progress_list_and_focus_line_are_the_turns_plan_not_rows() {
        let list = |id: u32, steps: Value| {
            json!({"type": "CORTEX_STEP_TYPE_GENERIC", "status": "CORTEX_STEP_STATUS_DONE",
                "generic": {"args": {"steps": steps.to_string()},
                    "result": {"result": "OK", "stepRenderInfo": {"title": "2 steps", "hidden": true}}},
                "metadata": {"toolCall": {"id": format!("call_{id}"), "name": "update_steps",
                    "argumentsJson": json!({"steps": steps}).to_string()}, "toolSource": {}}})
        };
        let focus = |id: u32, line: &str| {
            json!({"type": "CORTEX_STEP_TYPE_GENERIC", "status": "CORTEX_STEP_STATUS_DONE",
                "generic": {"args": {"focus": line},
                    "result": {"result": "OK", "stepRenderInfo": {"title": line, "hidden": true}}},
                "metadata": {"toolCall": {"id": format!("call_{id}"), "name": "update_focus",
                    "argumentsJson": json!({"focus": line}).to_string()}}})
        };
        let entry = |content: &str, status| PlanEntry {
            content: content.into(),
            status,
        };
        let mut projection = Projection::default();
        // Still being written: nothing to say yet, and no tool at work.
        let writing = json!({"type": "CORTEX_STEP_TYPE_GENERIC", "status": "CORTEX_STEP_STATUS_GENERATING",
            "metadata": {"toolCall": {"id": "call_1", "name": "update_steps"}}});
        assert!(
            projection
                .update("run", 0, &[json!(1)], &[writing])
                .unwrap()
                .is_empty()
        );
        assert!(!projection.running("run"));
        let begun = json!([{"status": "in_progress", "title": "Read a.txt"},
            {"status": "pending", "title": "Count lines and reply"}]);
        let running = vec![
            entry("Read a.txt", PlanEntryStatus::InProgress),
            entry("Count lines and reply", PlanEntryStatus::Pending),
        ];
        let events = projection
            .update(
                "run",
                0,
                &[json!(1), json!(2)],
                &[list(1, begun), focus(2, "Reading a.txt")],
            )
            .unwrap();
        assert_eq!(
            events,
            vec![
                SessionEventKind::PlanUpdated {
                    entries: running.clone(),
                    explanation: None,
                },
                SessionEventKind::PlanUpdated {
                    entries: running,
                    explanation: Some("Reading a.txt".into()),
                },
            ]
        );
        let ended = json!([{"status": "done", "title": "Read a.txt"},
            {"status": "failed", "title": "Count lines and reply"}]);
        let events = projection
            .update(
                "run",
                0,
                &[json!(3), json!(4)],
                &[list(3, ended), focus(4, "Replying")],
            )
            .unwrap();
        assert_eq!(
            events,
            vec![SessionEventKind::PlanUpdated {
                entries: vec![
                    entry("Read a.txt", PlanEntryStatus::Completed),
                    entry("Count lines and reply", PlanEntryStatus::Failed),
                ],
                explanation: None,
            }]
        );
        assert!(
            projection
                .interrupted_tools("run", ToolCallStatus::Cancelled)
                .is_empty()
        );
    }

    #[test]
    fn recorded_stream_revisions_produce_one_response_and_ignore_old_steps() {
        let recording: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/antigravity-server-state-recorded.json"
        ))
        .unwrap();
        let mut projection = Projection::default();
        let mut response = String::new();
        for frame in recording["frames"].as_array().unwrap() {
            if let Some(steps) = frame.pointer("/update/mainTrajectoryUpdate/stepsUpdate") {
                let empty = Vec::new();
                for event in projection
                    .update(
                        "recorded",
                        0,
                        steps["indices"].as_array().unwrap_or(&empty),
                        steps["steps"].as_array().unwrap_or(&empty),
                    )
                    .unwrap()
                {
                    match event {
                        SessionEventKind::AgentMessageChunk { text } => response.push_str(&text),
                        SessionEventKind::AgentMessageSnapshot { text } => response = text,
                        _ => {}
                    }
                }
            }
        }
        assert_eq!(response, "SYNCHORD_OK");
        assert!(!projection.ended_in_error());
        assert!(
            projection
                .update(
                    "recorded",
                    2,
                    &[json!(1)],
                    &[json!({"plannerResponse":{"response":"old"}})]
                )
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn recorded_tools_finish_despite_completed_nonfatal_error_rows() {
        let recorded: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/antigravity-server-tools-recorded.json"
        ))
        .unwrap();
        let mut projection = Projection::default();
        let steps = recorded["steps"].as_array().unwrap();
        let indices: Vec<_> = (0..steps.len()).map(|n| json!(n)).collect();
        let events = projection.update("tools", 0, &indices, steps).unwrap();
        assert!(!projection.ended_in_error());
        assert!(events.iter().any(|e| matches!(e,SessionEventKind::ToolCall {detail:Some(ToolDetail::Command{output:Some(o),exit_code:Some(0),..}),..} if o.text == "SYNCHORD_COMMAND")));
        assert!(events.iter().any(|e| matches!(e,SessionEventKind::ToolCall {detail:Some(ToolDetail::FileChanges{changes}),..} if changes.iter().any(|c|c.change==FileChangeKind::Added&&c.path=="/work/output.txt"))));
    }

    /// The shapes below are 2.19.1's own, recorded 2026-10-07 with paths and
    /// ids shortened: a read of a missing file the model went on from, and a
    /// run the server could not carry out.
    #[test]
    fn a_failed_tool_is_a_failed_row_and_not_a_failed_run() {
        let mut projection = Projection::default();
        let failed = json!({"type":"CORTEX_STEP_TYPE_VIEW_FILE","status":"CORTEX_STEP_STATUS_ERROR",
            "metadata":{"toolSource":"CORTEX_COMPONENT_SOURCE_BUILTIN"},
            "viewFile":{"absolutePathUri":"file:///work/missing.txt"},
            "error":{"shortError":"failed to read file: stat /work/missing.txt: no such file or directory"}});
        let steps = [
            json!({"type":"CORTEX_STEP_TYPE_USER_INPUT","status":"CORTEX_STEP_STATUS_DONE","userInput":{}}),
            json!({"type":"CORTEX_STEP_TYPE_PLANNER_RESPONSE","status":"CORTEX_STEP_STATUS_DONE","plannerResponse":{"stopReason":"STOP_REASON_STOP_PATTERN"}}),
            failed,
            json!({"type":"CORTEX_STEP_TYPE_VIEW_FILE","status":"CORTEX_STEP_STATUS_DONE",
                "metadata":{"toolSource":"CORTEX_COMPONENT_SOURCE_BUILTIN","toolSummary":"View input file"},
                "viewFile":{"absolutePathUri":"file:///work/input.txt"}}),
            json!({"type":"CORTEX_STEP_TYPE_PLANNER_RESPONSE","status":"CORTEX_STEP_STATUS_DONE","plannerResponse":{"response":"PROBE_INPUT","modifiedResponse":"PROBE_INPUT"}}),
        ];
        let indices: Vec<_> = (0..steps.len()).map(|n| json!(n)).collect();
        let events = projection.update("run", 0, &indices, &steps).unwrap();
        assert!(!projection.ended_in_error());
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, SessionEventKind::Notice { .. })),
            "the tool's own row says it failed"
        );
        assert!(events.iter().any(|e| matches!(e,
            SessionEventKind::ToolCall { status: ToolCallStatus::Failed, detail: Some(ToolDetail::Text { output: Some(output), .. }), .. }
                if output.text.contains("no such file or directory"))));
        assert!(events.iter().any(
            |e| matches!(e, SessionEventKind::AgentMessageChunk { text } if text == "PROBE_INPUT")
        ));
    }

    /// The server says what a step is for (`toolSummary`). A command keeps
    /// that sentence beside its command line; a file read is titled by it,
    /// or by the file, rather than by words of ours.
    #[test]
    fn a_step_keeps_the_servers_words_for_it() {
        let ran = tool_event(
            "run",
            1,
            &json!({"type":"CORTEX_STEP_TYPE_RUN_COMMAND","status":"CORTEX_STEP_STATUS_DONE",
                "metadata":{"toolSummary":"Check the formatting"},
                "runCommand":{"commandLine":"cargo fmt --check","combinedOutput":{"full":""},"exitCode":0}}),
        );
        let Some(SessionEventKind::ToolCall {
            title,
            detail:
                Some(ToolDetail::Command {
                    command,
                    description,
                    ..
                }),
            ..
        }) = ran
        else {
            panic!("{ran:?}")
        };
        assert_eq!(title, "cargo fmt --check");
        assert_eq!(command, "cargo fmt --check");
        assert_eq!(description.as_deref(), Some("Check the formatting"));
        let read = |metadata: Value| match tool_event(
            "run",
            2,
            &json!({"type":"CORTEX_STEP_TYPE_VIEW_FILE","status":"CORTEX_STEP_STATUS_DONE",
                    "metadata": metadata,
                    "viewFile":{"absolutePathUri":"file:///work/src/main.rs","content":"fn main() {}"}}),
        ) {
            Some(SessionEventKind::ToolCall { title, .. }) => title,
            other => panic!("{other:?}"),
        };
        assert_eq!(read(json!({"toolSummary":"View main.rs"})), "View main.rs");
        assert_eq!(read(json!({})), "/work/src/main.rs");
    }

    #[test]
    fn a_run_that_ends_on_an_error_message_failed_and_says_why_once() {
        let mut projection = Projection::default();
        let error = json!({"type":"CORTEX_STEP_TYPE_ERROR_MESSAGE","status":"CORTEX_STEP_STATUS_DONE",
            "errorMessage":{"error":{"userErrorMessage":"Agent execution terminated due to error.",
                "shortError":"failed to construct executor: model not found","errorCode":2},"shouldShowUser":true}});
        let steps = [
            json!({"type":"CORTEX_STEP_TYPE_USER_INPUT","status":"CORTEX_STEP_STATUS_DONE","userInput":{}}),
            error.clone(),
        ];
        let events = projection
            .update("run", 0, &[json!(0), json!(1)], &steps)
            .unwrap();
        assert!(projection.ended_in_error());
        let notices: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                SessionEventKind::Notice { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            notices,
            [
                "Agent execution terminated due to error (failed to construct executor: model not found)"
            ]
        );
        // The same step again, revised only in its metadata.
        let mut revised = error;
        revised["metadata"] = json!({"completedAt":"later"});
        assert!(
            projection
                .update("run", 0, &[json!(1)], &[revised])
                .unwrap()
                .is_empty()
        );
        // An empty error row at the start of a run is the server's own
        // bookkeeping; the run it opens is not a failed one.
        let mut quiet = Projection::default();
        let events = quiet
            .update(
                "run",
                0,
                &[json!(0), json!(1)],
                &[
                    json!({"type":"CORTEX_STEP_TYPE_ERROR_MESSAGE","status":"CORTEX_STEP_STATUS_DONE","errorMessage":{}}),
                    json!({"status":"CORTEX_STEP_STATUS_DONE","plannerResponse":{"response":"fine"}}),
                ],
            )
            .unwrap();
        assert!(!quiet.ended_in_error());
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, SessionEventKind::Notice { .. }))
        );
    }

    #[test]
    fn a_tool_without_a_shape_here_still_gets_its_row_and_finishes_it() {
        let mut projection = Projection::default();
        let proposed = json!({"type":"CORTEX_STEP_TYPE_GENERIC","status":"CORTEX_STEP_STATUS_RUNNING",
            "metadata":{"toolCall":{"id":"call_1","name":"list_resources"}},
            "generic":{"args":{"ServerName":"docs","toolSummary":"List docs resources"}}});
        let first = projection
            .update("run", 0, &[json!(3)], &[proposed])
            .unwrap();
        let (id, title) = match &first[0] {
            SessionEventKind::ToolCall {
                tool_call_id,
                title,
                status: ToolCallStatus::InProgress,
                ..
            } => (tool_call_id.clone(), title.clone()),
            other => panic!("{other:?}"),
        };
        assert_eq!(title, "List docs resources");
        let typed = json!({"type":"CORTEX_STEP_TYPE_LIST_RESOURCES","status":"CORTEX_STEP_STATUS_DONE",
            "metadata":{"toolSource":"CORTEX_COMPONENT_SOURCE_BUILTIN","toolSummary":"List docs resources"},
            "listResources":{"serverName":"docs"}});
        let done = projection.update("run", 0, &[json!(3)], &[typed]).unwrap();
        assert!(matches!(&done[0],
            SessionEventKind::ToolCall { tool_call_id, title, status: ToolCallStatus::Completed, .. }
                if tool_call_id == &id && title == "List docs resources"));
        // What is not a tool stays out of the tool list.
        assert!(
            tool_event(
                "run",
                4,
                &json!({"type":"CORTEX_STEP_TYPE_CHECKPOINT","status":"CORTEX_STEP_STATUS_DONE","checkpoint":{}})
            )
            .is_none()
        );
        // Two answers in one turn are two paragraphs.
        let mut text = Projection::default();
        let answers = [
            json!({"status":"CORTEX_STEP_STATUS_DONE","plannerResponse":{"response":"First."}}),
            json!({"status":"CORTEX_STEP_STATUS_DONE","plannerResponse":{"response":"Second."}}),
        ];
        text.update("run", 0, &[json!(0)], &answers[..1]).unwrap();
        let next = text.update("run", 0, &[json!(1)], &answers[1..]).unwrap();
        assert!(
            matches!(&next[0], SessionEventKind::AgentMessageChunk { text } if text == "\n\nSecond.")
        );
    }

    #[test]
    fn public_thought_tools_and_revisions_keep_identity_without_private_payloads() {
        let mut projection = Projection::default();
        let steps = [
            json!({"status":"CORTEX_STEP_STATUS_RUNNING","runCommand":{"commandLine":"printf ok","combinedOutput":{"full":"ok"}}}),
            json!({"status":"CORTEX_STEP_STATUS_DONE","plannerResponse":{"response":"first","thinking":"summary","rawThinking":"PRIVATE","signature":"SECRET"}}),
            json!({"status":"CORTEX_STEP_STATUS_DONE","metadata":{"toolCall":{"name":"write_to_file","arguments":"{\"TargetFile\":\"/work/file\"}"}},"generic":{"result":{"result":"written"}}}),
        ];
        let first = projection
            .update("cascade", 0, &[json!(0), json!(1), json!(2)], &steps)
            .unwrap();
        let encoded = serde_json::to_string(&first).unwrap();
        assert!(encoded.contains("summary") && encoded.contains("/work/file"));
        assert!(!encoded.contains("PRIVATE") && !encoded.contains("SECRET"));
        let tool_id = match &first[0] {
            SessionEventKind::ToolCall { tool_call_id, .. } => tool_call_id.clone(),
            _ => panic!(),
        };
        let next=projection.update("cascade",0,&[json!(0)],&[json!({"status":"CORTEX_STEP_STATUS_DONE","runCommand":{"commandLine":"printf ok","combinedOutput":{"full":"ok"},"exitCode":0}})]).unwrap();
        assert!(
            matches!(&next[0],SessionEventKind::ToolCall{tool_call_id,status:ToolCallStatus::Completed,detail:Some(ToolDetail::Command{output:Some(o),..}),..} if tool_call_id == &tool_id && o.text == "ok")
        );
        let revised=projection.update("cascade",0,&[json!(1)],&[json!({"plannerResponse":{"response":"replacement","thinkingRedacted":true,"thinking":"PRIVATE"}})]).unwrap();
        assert!(
            matches!(&revised[0],SessionEventKind::AgentMessageSnapshot{text} if text == "replacement")
        );
        assert!(!serde_json::to_string(&revised).unwrap().contains("PRIVATE"));
    }

    #[test]
    fn windows_file_uris_project_clean_drive_paths_and_read_copied_artifacts() {
        let root = tempfile::tempdir().unwrap();
        let brain = root.path().join("brain");
        std::fs::create_dir_all(&brain).unwrap();
        std::fs::write(brain.join("plan.md"), "# Plan\nWindows OK\n").unwrap();
        std::fs::write(
            brain.join(".synchord-artifact-origins.json"),
            r#"["C:\\Users\\me\\.gemini\\antigravity-synchord\\brain\\run"]"#,
        )
        .unwrap();
        let mut projection = Projection::reading(Outputs {
            folder: brain,
            images: ToolImageStore::new(root.path(), &synchord_protocol::SessionId::new()),
        });
        let steps = [
            json!({"type":"CORTEX_STEP_TYPE_VIEW_FILE","status":"CORTEX_STEP_STATUS_DONE",
                "metadata":{},
                "viewFile":{"absolutePathUri":"file:///C:/work/src/main.rs","content":"fn main() {}"}}),
            json!({"type":"CORTEX_STEP_TYPE_CODE_ACTION","status":"CORTEX_STEP_STATUS_DONE",
                "codeAction":{"description":"Write output","actionResult":{"edit":{"absoluteUri":"file:///c%3A/work/out.txt","createFile":true}}}}),
            json!({"type":"CORTEX_STEP_TYPE_CODE_ACTION","status":"CORTEX_STEP_STATUS_DONE",
                "codeAction":{"description":"Write plan","isArtifactFile":true,
                    "artifactMetadata":{"summary":"Plan summary","userFacing":true,"requestFeedback":true},
                    "actionResult":{"edit":{"absoluteUri":"file:///C:/Users/me/.gemini/antigravity-synchord/brain/run/plan.md"}}}}),
            // Its own probe script in the conversation's scratch folder: flagged an
            // artifact file by the server, a file edit to the person.
            json!({"type":"CORTEX_STEP_TYPE_CODE_ACTION","status":"CORTEX_STEP_STATUS_DONE",
                "codeAction":{"description":"Write probe","isArtifactFile":true,
                    "actionResult":{"edit":{"absoluteUri":"file:///C:/Users/me/.gemini/antigravity-synchord/brain/run/scratch/probe3.py","createFile":true}}}}),
        ];
        let events = projection
            .update("run", 0, &[json!(0), json!(1), json!(2), json!(3)], &steps)
            .unwrap();
        assert!(matches!(
            &events[0],
            SessionEventKind::ToolCall {
                title,
                detail: Some(ToolDetail::Text { input: Some(input), .. }),
                ..
            } if title == r"C:\work\src\main.rs" && input.text == r"C:\work\src\main.rs"
        ));
        assert!(matches!(
            &events[1],
            SessionEventKind::ToolCall {
                detail: Some(ToolDetail::FileChanges { changes }),
                ..
            } if changes.len() == 1 && changes[0].path == r"c:\work\out.txt"
        ));
        assert!(matches!(
            &events[2],
            SessionEventKind::ToolCall {
                detail: Some(ToolDetail::Artifact { name, path: Some(path), content: Some(content), review: true, .. }),
                ..
            } if name == "plan.md"
                && path == r"C:\Users\me\.gemini\antigravity-synchord\brain\run\plan.md"
                && content.text == "# Plan\nWindows OK\n"
        ));
        assert!(matches!(
            &events[3],
            SessionEventKind::ToolCall {
                detail: Some(ToolDetail::FileChanges { changes }),
                ..
            } if changes.len() == 1 && changes[0].path.ends_with(r"brain\run\scratch\probe3.py")
        ));
    }

    #[test]
    fn generic_agy_edit_and_workflow_tools_project_cleanly() {
        let edit = tool_event(
            "run",
            1,
            &json!({
                "type": "CORTEX_STEP_TYPE_GENERIC",
                "status": "CORTEX_STEP_STATUS_DONE",
                "metadata": {"toolCall": {"id": "call_edit", "name": "edit_file"}},
                "generic": {"args": {"Path": "/ws/a.rs"}}
            }),
        )
        .unwrap();
        assert!(matches!(
            edit,
            SessionEventKind::ToolCall {
                kind: Some(ToolKind::Edit),
                status: ToolCallStatus::Completed,
                detail: Some(ToolDetail::FileChanges { changes }),
                ..
            } if changes.len() == 1 && changes[0].path == "/ws/a.rs" && changes[0].diff.is_none()
        ));

        let waiting_write = tool_event(
            "run",
            3,
            &json!({
                "type": "CORTEX_STEP_TYPE_GENERIC",
                "status": "CORTEX_STEP_STATUS_WAITING",
                "metadata": {"toolCall": {
                    "id": "call_write",
                    "name": "write_file",
                    "argumentsJson": r#"{"Path":"/ws/.agents/hooks.json","Content":"{\"PreInvocation\":[]}"}"#
                }},
                "generic": {}
            }),
        )
        .unwrap();
        assert!(matches!(
            waiting_write,
            SessionEventKind::ToolCall {
                kind: Some(ToolKind::Edit),
                status: ToolCallStatus::Pending,
                detail: Some(ToolDetail::FileChanges { changes }),
                ..
            } if changes.len() == 1
                && changes[0].path == "/ws/.agents/hooks.json"
                && changes[0]
                    .diff
                    .as_ref()
                    .is_some_and(|d| d.text.contains("PreInvocation"))
        ));

        let workflow = tool_event(
            "run",
            2,
            &json!({
                "type": "CORTEX_STEP_TYPE_GENERIC",
                "status": "CORTEX_STEP_STATUS_DONE",
                "metadata": {"toolCall": {"id": "call_wf", "name": "run_workflow"}},
                "generic": {"args": {"Description": "Fan out review"}}
            }),
        )
        .unwrap();
        assert!(matches!(
            workflow,
            SessionEventKind::ToolCall {
                kind: Some(ToolKind::Agent),
                status: ToolCallStatus::Completed,
                ..
            }
        ));
    }

    #[test]
    fn synchord_desktop_and_team_mcp_steps_project_cleanly_from_generic_and_mcp_tool() {
        let generic_browser = tool_event(
            "run",
            1,
            &json!({
                "type": "CORTEX_STEP_TYPE_GENERIC",
                "status": "CORTEX_STEP_STATUS_DONE",
                "metadata": {"toolCall": {
                    "id": "call_b",
                    "name": "synchord_browser",
                    "arguments": "{\"action\":\"open\",\"url\":\"https://example.test/\"}"
                }},
                "generic": {"result": {"result": "Opened page"}}
            }),
        )
        .unwrap();
        assert!(matches!(
            generic_browser,
            SessionEventKind::ToolCall {
                title,
                kind: Some(ToolKind::Mcp),
                status: ToolCallStatus::Completed,
                detail: Some(ToolDetail::Mcp { server, tool, result: Some(result), .. }),
                ..
            } if title == "synchord_browser: open https://example.test/"
                && server == "synchord_browser"
                && tool == "synchord_browser"
                && result.text == "Opened page"
        ));

        let generic_team = tool_event(
            "run",
            2,
            &json!({
                "type": "CORTEX_STEP_TYPE_GENERIC",
                "status": "CORTEX_STEP_STATUS_DONE",
                "metadata": {"toolCall": {
                    "id": "call_t",
                    "name": "synchord_team",
                    "arguments": "{\"action\":\"list\"}"
                }},
                "generic": {"result": {"result": "{\"enabled\":true}"}}
            }),
        )
        .unwrap();
        assert!(matches!(
            generic_team,
            SessionEventKind::ToolCall {
                title,
                kind: Some(ToolKind::Mcp),
                detail: Some(ToolDetail::Mcp { server, tool, result: Some(result), .. }),
                ..
            } if title == "synchord_team"
                && server == "synchord_team"
                && tool == "synchord_team"
                && result.text == "{\"enabled\":true}"
        ));

        let mcp_windows = tool_event(
            "run",
            3,
            &json!({
                "type": "CORTEX_STEP_TYPE_MCP_TOOL",
                "status": "CORTEX_STEP_STATUS_DONE",
                "mcpTool": {
                    "serverName": "synchord_windows-deadbeef",
                    "toolCall": {
                        "name": "synchord_windows",
                        "arguments": "{\"action\":\"inspect\",\"window\":\"123\"}"
                    },
                    "resultString": "Window tree"
                }
            }),
        )
        .unwrap();
        assert!(matches!(
            mcp_windows,
            SessionEventKind::ToolCall {
                title,
                kind: Some(ToolKind::Mcp),
                detail: Some(ToolDetail::Mcp { server, tool, result: Some(result), .. }),
                ..
            } if title == "synchord_windows: inspect 123"
                && server == "synchord_windows"
                && tool == "synchord_windows"
                && result.text == "Window tree"
        ));
    }
}
