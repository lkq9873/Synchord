//! Export the saved Synchord transcript without consulting native auth,
//! querying a model, or reading workspace files.
mod redact;

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::Path;

use synchord_protocol::{
    AgentPath, ExportSessionParams, ExportSessionResponse, PlanEntry, PlanEntryStatus, RpcClient,
    RpcRequest, SessionEvent, SessionEventKind as Event, ToolCallId, ToolCallStatus, ToolDetail,
    TurnId,
};

use crate::event_journal::EventJournal;
use crate::persistence::StoredSessionIdentity;

// Leave room in a 16 MiB RPC frame even when every byte needs JSON escaping.
const MAX_INLINE_BYTES: usize = 2 * 1024 * 1024;

pub(crate) async fn handle_request(
    client: &RpcClient,
    state: &crate::ServerState,
    request: RpcRequest,
) -> crate::RequestOutcome {
    let params: ExportSessionParams = match serde_json::from_value(request.params) {
        Ok(params) => params,
        Err(error) => {
            client
                .respond_error(request.id, -32602, format!("invalid params: {error}"))
                .await?;
            return Ok(true);
        }
    };
    let stored = {
        let store = state.durable_store.lock().await;
        store
            .session(&params.session_id)
            .map(|session| (store.root().to_owned(), session.clone()))
    };
    let Some((root, stored)) = stored else {
        client
            .respond_error(request.id, -32004, "durable session not found")
            .await?;
        return Ok(true);
    };
    let result = tokio::task::spawn_blocking(move || export(&root, &stored, params.path))
        .await
        .map_err(|error| format!("Could not finish the conversation export: {error}"))
        .and_then(|result| result);
    match result {
        Ok(response) => {
            client
                .respond_success(request.id, serde_json::to_value(response)?)
                .await?
        }
        Err(message) => client.respond_error(request.id, -32021, message).await?,
    }
    Ok(true)
}

fn export(
    root: &Path,
    session: &StoredSessionIdentity,
    destination: Option<AgentPath>,
) -> Result<ExportSessionResponse, String> {
    let page = EventJournal::read_passive_all(root, &session.session_id)
        .map_err(|error| format!("Could not read the conversation for export: {error}"))?;
    let has_record = page.snapshot.is_some()
        || !page.events.is_empty()
        || EventJournal::stamp(root, &session.session_id).is_ok_and(|file| file.is_some());
    let history_complete = has_record && !page.compacted_prefix_omitted && !page.has_more;
    let title = session.title().trim();
    let title = if title.is_empty() {
        "Conversation"
    } else {
        title
    };
    let markdown = redact::text(&render(title, &page.events, history_complete, |turn| {
        crate::turn_attribution::read(root, &session.session_id, turn).map_or_else(
            |_| Vec::new(),
            |record| {
                record
                    .changes
                    .into_iter()
                    .map(|change| change.path.as_str().to_owned())
                    .collect()
            },
        )
    }));
    if let Some(path) = destination {
        write_new(Path::new(path.as_str()), markdown.as_bytes())?;
        return Ok(ExportSessionResponse::File {
            path,
            bytes: markdown.len() as u64,
            history_complete,
        });
    }
    if markdown.len() > MAX_INLINE_BYTES {
        return Err(
            "This conversation is too large to return as text. Choose a file for the export."
                .into(),
        );
    }
    Ok(ExportSessionResponse::Text {
        markdown,
        history_complete,
    })
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if path.file_name().is_none() {
        return Err("Choose a filename for the conversation export.".to_owned());
    }
    crate::atomic_file::write_new(path, bytes).map_err(|error| {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            "The export file already exists. Choose a different filename.".to_owned()
        } else {
            format!("Could not write the conversation export: {error}")
        }
    })
}

#[derive(Default)]
struct Turn {
    prompt: String,
    reply: String,
    outputs: Vec<String>,
    model: Option<String>,
    steps: HashMap<ToolCallId, Step>,
    plan: Vec<PlanEntry>,
    files: BTreeSet<String>,
    attachments: Vec<String>,
    mentions: Vec<String>,
}

fn format_mention(mention: &synchord_protocol::ContextMentionSummary) -> String {
    let kind = match mention.kind {
        synchord_protocol::ContextMentionKind::Conversation => "conversation",
        synchord_protocol::ContextMentionKind::Terminal => "terminal",
        synchord_protocol::ContextMentionKind::Rule => "rule",
        synchord_protocol::ContextMentionKind::McpTool => "MCP tool",
        synchord_protocol::ContextMentionKind::McpResource => "MCP resource",
        synchord_protocol::ContextMentionKind::McpPrompt => "MCP prompt",
    };
    match mention.server_name.as_deref() {
        Some(server) => format!("@{} ({kind}, {server})", mention.label),
        None => format!("@{} ({kind})", mention.label),
    }
}

struct Step {
    first: u64,
    label: String,
    status: ToolCallStatus,
}

impl Turn {
    fn apply(&mut self, event: &SessionEvent) {
        match &event.event {
            Event::TurnStarted {
                prompt,
                attachments,
                mentions,
                ..
            } => {
                self.prompt.clone_from(prompt);
                self.attachments = attachments
                    .iter()
                    .map(|attachment| attachment.name.clone())
                    .collect();
                self.mentions = mentions.iter().map(format_mention).collect();
            }
            Event::TurnSteered {
                prompt,
                attachments,
                mentions,
                ..
            } => {
                if !self.prompt.is_empty() {
                    self.prompt.push_str("\n\n");
                }
                self.prompt.push_str(prompt);
                self.attachments
                    .extend(attachments.iter().map(|attachment| attachment.name.clone()));
                self.mentions.extend(mentions.iter().map(format_mention));
            }
            Event::TurnModelSelected { model_for_turn } => {
                self.model = Some(model_for_turn.clone())
            }
            Event::AgentMessageChunk { text } => self.reply.push_str(text),
            Event::AgentMessageSnapshot { text } => self.reply.clone_from(text),
            Event::CommandOutput { text } => self.outputs.push(text.clone()),
            Event::PlanUpdated { entries, .. } => self.plan.clone_from(entries),
            Event::ToolCall {
                tool_call_id,
                title,
                status,
                detail,
                ..
            } => {
                let step = self
                    .steps
                    .entry(tool_call_id.clone())
                    .or_insert_with(|| Step {
                        first: event.seq,
                        label: title.clone(),
                        status: status.clone(),
                    });
                step.status = status.clone();
                match detail {
                    Some(ToolDetail::Command { command, .. }) => step.label.clone_from(command),
                    Some(ToolDetail::FileChanges { changes }) => {
                        for change in changes {
                            self.files.insert(change.path.clone());
                            if let Some(destination) = &change.move_path {
                                self.files.insert(destination.clone());
                            }
                        }
                    }
                    _ => {}
                }
            }
            Event::TurnDiffUpdated { diff: Some(diff) } => {
                for path in diff.text.lines().filter_map(diff_path) {
                    self.files.insert(path.to_owned());
                }
            }
            _ => {}
        }
    }

    fn write(self, out: &mut String, files: &mut BTreeSet<String>) {
        if !self.prompt.is_empty() || !self.attachments.is_empty() || !self.mentions.is_empty() {
            out.push_str("## User\n\n");
            block(out, &self.prompt);
            for name in &self.attachments {
                let _ = writeln!(out, "- Attachment — {}", one_line(name));
            }
            for mention in &self.mentions {
                let _ = writeln!(out, "- Mention — {}", one_line(mention));
            }
            if !self.attachments.is_empty() || !self.mentions.is_empty() {
                out.push('\n');
            }
        }
        if let Some(model) = self.model {
            let _ = writeln!(out, "_Model for this turn — {}_\n", one_line(&model));
        }
        if !self.reply.is_empty() {
            out.push_str("## Assistant\n\n");
            block(out, &self.reply);
        }
        for output in self.outputs {
            block(out, &output);
        }
        if !self.plan.is_empty() {
            out.push_str("### Plan\n\n");
            for entry in self.plan {
                let status = match entry.status {
                    PlanEntryStatus::Pending => "pending",
                    PlanEntryStatus::InProgress => "in progress",
                    PlanEntryStatus::Completed => "completed",
                    PlanEntryStatus::Cancelled => "cancelled",
                    PlanEntryStatus::Failed => "failed",
                };
                let _ = writeln!(out, "- {} — {status}", one_line(&entry.content));
            }
            out.push('\n');
        }
        if !self.steps.is_empty() {
            out.push_str("### Steps\n\n");
            let mut steps: Vec<_> = self.steps.into_values().collect();
            steps.sort_by_key(|step| step.first);
            for step in steps {
                let _ = writeln!(
                    out,
                    "- {} — {}",
                    one_line(&step.label),
                    step_status(&step.status)
                );
            }
            out.push('\n');
        }
        files.extend(self.files);
    }
}

fn render(
    title: &str,
    events: &[SessionEvent],
    history_complete: bool,
    observed_files: impl Fn(&TurnId) -> Vec<String>,
) -> String {
    let mut out = format!("# {}\n\n", one_line(title));
    if !history_complete {
        out.push_str("> Some earlier conversation history is unavailable.\n\n");
    }
    let held = crate::session::held_turns(events);
    let mut turns: HashMap<TurnId, Turn> = held
        .iter()
        .map(|turn| (turn.id.clone(), Turn::default()))
        .collect();
    for event in events {
        if let Some(turn) = event.turn_id.as_ref().and_then(|id| turns.get_mut(id)) {
            turn.apply(event);
        }
    }
    let mut files = BTreeSet::new();
    for turn in held {
        if let Some(entry) = turns.remove(&turn.id) {
            entry.write(&mut out, &mut files);
            files.extend(observed_files(&turn.id));
        }
    }
    out.push_str("## Changed files\n\n");
    if !files.is_empty() {
        for file in files {
            let _ = writeln!(out, "- {}", one_line(&file));
        }
    } else {
        out.push_str("No file changes were recorded.\n");
    }
    out
}

fn diff_path(line: &str) -> Option<&str> {
    let reference = line
        .strip_prefix("+++ ")
        .or_else(|| line.strip_prefix("--- "))?;
    let path = reference.split('\t').next()?.trim_matches('"');
    path.strip_prefix("b/").or_else(|| path.strip_prefix("a/"))
}

fn step_status(status: &ToolCallStatus) -> &'static str {
    match status {
        ToolCallStatus::Pending => "pending",
        ToolCallStatus::InProgress => "in progress",
        ToolCallStatus::Completed => "completed",
        ToolCallStatus::Failed => "failed",
        ToolCallStatus::Cancelled => "cancelled",
    }
}

fn one_line(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn block(out: &mut String, value: &str) {
    if !value.is_empty() {
        out.push_str(value);
        out.push_str("\n\n");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use synchord_protocol::{FileChangeKind, SessionId, ToolFileChange, TurnStatus};

    #[test]
    fn projections_keep_latest_messages_steps_and_files_and_exclude_a_rewind() {
        let id = SessionId::new();
        let kept = TurnId::new();
        let rewound = TurnId::new();
        let events = [
            (
                &kept,
                Event::TurnStarted {
                    prompt: "Use OPENAI_API_KEY=\"synthetic-long-secret\"\nKeep this.".into(),
                    attachments: Vec::new(),
                    skill: None,
                    mentions: vec![synchord_protocol::ContextMentionSummary {
                        kind: synchord_protocol::ContextMentionKind::Rule,
                        id: "file:///workspace/.agent/rules/style.md".into(),
                        label: "style.md".into(),
                        description: Some("Code style".into()),
                        server_name: None,
                        mime_type: None,
                        selection_bytes: None,
                    }],
                    origin: None,
                },
            ),
            (
                &kept,
                Event::AgentMessageChunk {
                    text: "old text".into(),
                },
            ),
            (
                &kept,
                Event::AgentMessageSnapshot {
                    text: "Updated. ghp_".into(),
                },
            ),
            (
                &kept,
                Event::AgentMessageChunk {
                    text: "synthetictoken123".into(),
                },
            ),
            (
                &kept,
                Event::ToolCall {
                    tool_call_id: ToolCallId::new(),
                    title: "Edit notes".into(),
                    kind: None,
                    status: ToolCallStatus::Completed,
                    detail: Some(ToolDetail::FileChanges {
                        changes: vec![ToolFileChange {
                            path: "notes.txt".into(),
                            change: FileChangeKind::Modified,
                            move_path: None,
                            diff: None,
                        }],
                    }),
                },
            ),
            (
                &kept,
                Event::TurnCompleted {
                    status: TurnStatus::Completed,
                    stop_reason: "done".into(),
                },
            ),
            (
                &rewound,
                Event::TurnStarted {
                    prompt: "Withdrawn words".into(),
                    attachments: Vec::new(),
                    skill: None,
                    mentions: Vec::new(),
                    origin: None,
                },
            ),
            (
                &rewound,
                Event::ConversationRewound {
                    to_before: rewound.clone(),
                },
            ),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (turn, event))| SessionEvent {
            session_id: id.clone(),
            seq: i as u64 + 1,
            turn_id: Some(turn.clone()),
            event,
        })
        .collect::<Vec<_>>();
        let result = redact::text(&render("A conversation", &events, false, |_| {
            vec!["build.log".into()]
        }));
        for text in [
            "Keep this.",
            "- Mention — @style.md (rule)",
            "Updated. [redacted]",
            "Edit notes — completed",
            "notes.txt",
            "build.log",
            "Some earlier conversation history is unavailable.",
        ] {
            assert!(result.contains(text), "{result}");
        }
        for text in [
            "old text",
            "Withdrawn words",
            "synthetictoken123",
            "synthetic-long-secret",
        ] {
            assert!(!result.contains(text), "{result}");
        }
    }

    #[test]
    fn file_export_publishes_the_exact_bytes_and_refuses_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("conversation.md");
        assert!(write_new(&path, b"# Saved\n").is_ok());
        assert_eq!(std::fs::read(&path).unwrap(), b"# Saved\n");
        let error = write_new(&path, b"replace existing").unwrap_err();
        assert_eq!(
            error,
            "The export file already exists. Choose a different filename."
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"# Saved\n");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
