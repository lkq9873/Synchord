//! Durable person-authored selections. No vendor-specific review API is needed.
mod evidence;

use std::{fmt::Write as _, path::Path, sync::Arc};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use synchord_protocol::{
    AddFeedbackParams, EditFeedbackParams, FeedbackDraft, FeedbackResponse, FeedbackSend,
    FeedbackSendStatus, FeedbackTarget, ListFeedbackParams, PreviewFeedbackResponse,
    RemoveFeedbackParams, RpcClient, RpcRequest, SendFeedbackParams, SessionEventKind, SessionId,
};

use crate::ServerState;

pub(crate) const DIRECTORY: &str = "feedback";
const MAX_BYTES: u64 = 1024 * 1024;
const STALE: i32 = -32043;
type Answer = Result<Value, (i32, String)>;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    schema_version: u32,
    revision: u32,
    drafts: Vec<FeedbackDraft>,
    last_send: Option<FeedbackSend>,
    /// Exact durable acceptance marker; not client-authored.
    sent_prompt: Option<String>,
}

impl Default for Record {
    fn default() -> Self {
        Self {
            schema_version: 1,
            revision: 0,
            drafts: Vec::new(),
            last_send: None,
            sent_prompt: None,
        }
    }
}

impl Record {
    fn response(&self) -> FeedbackResponse {
        FeedbackResponse {
            revision: self.revision,
            drafts: self.drafts.clone(),
            last_send: self.last_send.clone(),
        }
    }
    fn check(&self, revision: u32) -> Result<(), (i32, String)> {
        if revision != self.revision {
            return Err((
                STALE,
                "Feedback drafts changed; reload them before editing or sending".into(),
            ));
        }
        Ok(())
    }
    fn advance(&mut self) -> Result<(), (i32, String)> {
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or((STALE, "Feedback revision limit reached".into()))?;
        Ok(())
    }
}

fn read(root: &Path, session: &SessionId) -> Result<Record, String> {
    match std::fs::symlink_metadata(root.join(DIRECTORY)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Record::default()),
        Err(e) => return Err(e.to_string()),
        Ok(m) if !m.is_dir() || m.file_type().is_symlink() => {
            return Err("Invalid feedback directory".into());
        }
        Ok(_) => {}
    }
    let path = root.join(DIRECTORY).join(format!(
        "{}.json",
        crate::event_journal::encoded_session_id(session)
    ));
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Record::default()),
        Err(e) => return Err(e.to_string()),
        Ok(m) if !m.is_file() || m.file_type().is_symlink() || m.len() > MAX_BYTES => {
            return Err("Feedback record is invalid or too large".into());
        }
        Ok(_) => {}
    }
    let record: Record = serde_json::from_slice(&std::fs::read(path).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    if record.schema_version != 1 || record.drafts.len() > 32 {
        return Err("Unsupported or oversized feedback record".into());
    }
    Ok(record)
}

fn write(root: &Path, session: &SessionId, record: &Record) -> Result<(), String> {
    let directory = root.join(DIRECTORY);
    std::fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
    if std::fs::symlink_metadata(&directory)
        .map_err(|e| e.to_string())?
        .file_type()
        .is_symlink()
    {
        return Err("Invalid feedback directory".into());
    }
    let bytes = serde_json::to_vec(record).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("Feedback storage limit reached".into());
    }
    crate::persistence::write_atomically(
        &directory,
        &format!("{}.json", crate::event_journal::encoded_session_id(session)),
        &bytes,
    )
    .map_err(|e| e.to_string())
}

fn parse<T: DeserializeOwned>(value: Value) -> Result<T, (i32, String)> {
    serde_json::from_value(value).map_err(|e| (-32602, e.to_string()))
}
fn value(value: impl Serialize) -> Answer {
    serde_json::to_value(value).map_err(|e| (-32603, e.to_string()))
}
fn invalid(error: impl ToString) -> (i32, String) {
    (-32602, error.to_string())
}
fn internal(error: impl ToString) -> (i32, String) {
    (-32603, error.to_string())
}
fn words(text: &str, max: usize, name: &str) -> Result<(), (i32, String)> {
    if text.trim().is_empty() || text.len() > max || text.contains('\0') {
        return Err(invalid(format!(
            "{name} requires 1–{max} UTF-8 bytes without NUL"
        )));
    }
    Ok(())
}

/// A pending receipt is resolved from the journal after a crash, never replayed.
fn recover(root: &Path, session: &SessionId, record: &mut Record) -> Result<(), String> {
    let Some(send) = record
        .last_send
        .as_mut()
        .filter(|s| s.status == FeedbackSendStatus::Sending)
    else {
        return Ok(());
    };
    let mut turn = None;
    crate::event_journal::EventJournal::with_passive_history(root, session, |history| {
        history.visit(1, history.last_seq, |e| {
            if let SessionEventKind::TurnStarted { prompt, .. } = &e.event
                && Some(prompt) == record.sent_prompt.as_ref()
            {
                turn = e.turn_id.clone();
                return false;
            }
            true
        })
    })
    .map_err(|e| e.to_string())?;
    send.status = if turn.is_some() {
        FeedbackSendStatus::Sent
    } else {
        FeedbackSendStatus::Uncertain
    };
    send.turn_id = turn;
    if send.status == FeedbackSendStatus::Sent {
        record.drafts.clear();
    }
    record.sent_prompt = None;
    write(root, session, record)
}

fn quoted(out: &mut String, text: &str) {
    for line in text.split('\n') {
        let _ = writeln!(out, "> {line}");
    }
}

fn compose(drafts: &[FeedbackDraft], prompt: &str) -> String {
    let mut out = String::from("Please address this feedback on the quoted evidence.\n");
    if !prompt.trim().is_empty() {
        out.push('\n');
        out.push_str(prompt);
        out.push('\n');
    }
    for (i, draft) in drafts.iter().enumerate() {
        let _ = write!(out, "\nFeedback {} — ", i + 1);
        match &draft.target {
            FeedbackTarget::Answer { turn_id, ranges } => {
                let _ = writeln!(
                    out,
                    "answer in turn {turn_id} (events {}–{})",
                    ranges[0].seq,
                    ranges.last().expect("validated ranges").seq
                );
            }
            FeedbackTarget::Diff {
                repository,
                path,
                revision,
                layer,
                side,
                start_line,
                end_line,
            } => {
                let _ = writeln!(
                    out,
                    "{}:{start_line}–{end_line} ({layer:?}, {side:?}; repository {}; revision {revision})",
                    path.as_str(),
                    repository.as_str()
                );
            }
        }
        out.push_str("Selected evidence:\n");
        quoted(&mut out, &draft.selected_text);
        out.push_str("Your comment:\n");
        quoted(&mut out, &draft.comment);
    }
    out
}

async fn handle(state: &Arc<ServerState>, method: &str, params: Value) -> Answer {
    // Includes send admission and its receipt: concurrent edits cannot consume a
    // different batch, and a retried revision cannot start another turn.
    let _gate = state.feedback.lock().await;
    let id: ListFeedbackParams = parse(serde_json::json!({"sessionId":params.get("sessionId")}))?;
    let (root, workspace) = {
        let store = state.durable_store.lock().await;
        let stored = store
            .session(&id.session_id)
            .ok_or((-32004, "Conversation not found".into()))?;
        (
            store.root().to_path_buf(),
            crate::team::launch_workspace(state, stored),
        )
    };
    let session = &id.session_id;
    let mut record = read(&root, session).map_err(internal)?;
    recover(&root, session, &mut record).map_err(internal)?;
    match method {
        "session.feedback.list" => {
            let _: ListFeedbackParams = parse(params)?;
        }
        "session.feedback.add" => {
            let p: AddFeedbackParams = parse(params)?;
            record.check(p.revision)?;
            words(&p.comment, 4096, "Comment")?;
            if p.selected_text.len() > 16 * 1024 || p.selected_text.contains('\0') {
                return Err(invalid("Selected text exceeds 16 KiB or contains NUL"));
            }
            if record.drafts.len() >= 32 {
                return Err(invalid("At most 32 feedback drafts per conversation"));
            }
            evidence::validate(
                &root,
                session,
                Path::new(workspace.as_str()),
                &p.target,
                &p.selected_text,
            )
            .await
            .map_err(|e| (STALE, e))?;
            record.drafts.push(FeedbackDraft {
                id: uuid::Uuid::new_v4().to_string(),
                target: p.target,
                selected_text: p.selected_text,
                comment: p.comment,
            });
            record.advance()?;
            write(&root, session, &record).map_err(internal)?;
        }
        "session.feedback.edit" => {
            let p: EditFeedbackParams = parse(params)?;
            record.check(p.revision)?;
            words(&p.comment, 4096, "Comment")?;
            record
                .drafts
                .iter_mut()
                .find(|d| d.id == p.id)
                .ok_or(invalid("Feedback draft not found in this conversation"))?
                .comment = p.comment;
            record.advance()?;
            write(&root, session, &record).map_err(internal)?;
        }
        "session.feedback.remove" => {
            let p: RemoveFeedbackParams = parse(params)?;
            record.check(p.revision)?;
            let at = record
                .drafts
                .iter()
                .position(|d| d.id == p.id)
                .ok_or(invalid("Feedback draft not found in this conversation"))?;
            record.drafts.remove(at);
            record.advance()?;
            write(&root, session, &record).map_err(internal)?;
        }
        "session.feedback.preview" | "session.feedback.send" => {
            let p: SendFeedbackParams = parse(params)?;
            if method.ends_with(".send")
                && record
                    .last_send
                    .as_ref()
                    .is_some_and(|s| s.draft_revision == p.revision)
            {
                return value(record.response());
            }
            record.check(p.revision)?;
            if record.drafts.is_empty() {
                return Err(invalid("Add feedback before sending"));
            }
            if p.prompt.len() > 16 * 1024 || p.prompt.contains('\0') {
                return Err(invalid("Additional request exceeds 16 KiB or contains NUL"));
            }
            let _git = state.git_mutation.lock().await;
            for draft in &record.drafts {
                evidence::validate(
                    &root,
                    session,
                    Path::new(workspace.as_str()),
                    &draft.target,
                    &draft.selected_text,
                )
                .await
                .map_err(|e| (STALE, e))?;
            }
            let mut prompt = compose(&record.drafts, &p.prompt);
            if method.ends_with(".preview") {
                return value(PreviewFeedbackResponse {
                    revision: record.revision,
                    prompt,
                });
            }
            let send = FeedbackSend {
                id: uuid::Uuid::new_v4().to_string(),
                draft_revision: record.revision,
                status: FeedbackSendStatus::Sending,
                turn_id: None,
            };
            let _ = writeln!(prompt, "\nSynchord feedback batch: {}", send.id);
            record.last_send = Some(send);
            record.sent_prompt = Some(prompt.clone());
            record.advance()?;
            write(&root, session, &record).map_err(internal)?;
            let turn = match crate::start_turn_now(
                state,
                session,
                prompt,
                Vec::new(),
                None,
                crate::TurnSource::Forwarded(None),
            )
            .await
            {
                Ok(turn) => turn,
                Err(error) => {
                    record.last_send = None;
                    record.sent_prompt = None;
                    write(&root, session, &record).map_err(internal)?;
                    return Err((error.code, error.message));
                }
            };
            let send = record.last_send.as_mut().expect("pending send");
            send.status = FeedbackSendStatus::Sent;
            send.turn_id = Some(turn);
            record.drafts.clear();
            record.sent_prompt = None;
            write(&root, session, &record).map_err(internal)?;
        }
        _ => return Err((-32601, "Unknown feedback method".into())),
    }
    value(record.response())
}

pub(crate) async fn handle_request(
    client: &RpcClient,
    state: &Arc<ServerState>,
    request: RpcRequest,
) -> crate::RequestOutcome {
    match handle(state, &request.method, request.params).await {
        Ok(value) => client.respond_success(request.id, value).await?,
        Err((code, error)) => client.respond_error(request.id, code, error).await?,
    }
    Ok(true)
}

pub(crate) fn prune_except(root: &Path, retained: &[SessionId]) -> std::io::Result<()> {
    let directory = root.join(DIRECTORY);
    if !directory.exists() {
        return Ok(());
    }
    if std::fs::symlink_metadata(&directory)?
        .file_type()
        .is_symlink()
    {
        return Err(std::io::Error::other("Invalid feedback directory"));
    }
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_type()?.is_file()
            && !retained.iter().any(|id| {
                entry.file_name()
                    == format!("{}.json", crate::event_journal::encoded_session_id(id)).as_str()
            })
        {
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}
