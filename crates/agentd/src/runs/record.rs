//! One atomic, private record per run, including the worktree merge bases.
use crate::team::isolation::HeadWorktree;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::Mutex,
};
use synchord_protocol::*;

pub(super) const DIRECTORY: &str = "runs";
const MAX_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Record {
    pub schema_version: u32,
    pub run: CollaborationRun,
    pub worktrees: HashMap<String, HeadWorktree>,
    #[serde(default)]
    pub base: Option<HeadWorktree>,
    #[serde(default)]
    pub evaluator_session_ids: Vec<SessionId>,
}

impl Record {
    pub(super) fn record_evaluator(&mut self, session: &SessionId) {
        if !self.evaluator_session_ids.contains(session) {
            self.evaluator_session_ids.push(session.clone());
        }
    }
}

pub(crate) struct Runs {
    pub(super) root: PathBuf,
    records: Mutex<HashMap<RunId, Record>>,
    pub(super) workers: Mutex<HashMap<RunId, super::Control>>,
    pub(super) mutations: tokio::sync::Mutex<()>,
}

impl Runs {
    pub(crate) fn load(root: &Path) -> Self {
        let mut records = HashMap::new();
        if let Ok(entries) = fs::read_dir(root.join(DIRECTORY)) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_none_or(|ext| ext != "json") {
                    continue;
                }
                let read = || -> Option<Record> {
                    let mut bytes = Vec::new();
                    fs::File::open(&path)
                        .ok()?
                        .take(MAX_BYTES + 1)
                        .read_to_end(&mut bytes)
                        .ok()?;
                    if bytes.len() as u64 > MAX_BYTES {
                        return None;
                    }
                    let record: Record = serde_json::from_slice(&bytes).ok()?;
                    (record.schema_version == 1 && file(root, &record.run.run_id) == path)
                        .then_some(record)
                };
                let Some(mut record) = read() else {
                    eprintln!(
                        "agentd durability warning: unreadable run {}",
                        path.display()
                    );
                    continue;
                };
                if record.run.status.is_active() {
                    record.run.status = RunStatus::Interrupted;
                    super::discussion::recover(root, &mut record);
                    if let Some(pipeline) = &mut record.run.review_loop {
                        pipeline.outcome = Some(RunReviewLoopOutcome::Interrupted);
                        for round in &mut pipeline.rounds {
                            if matches!(
                                round.status,
                                RunReviewRoundStatus::Implementing
                                    | RunReviewRoundStatus::Reviewing
                            ) {
                                round.status = RunReviewRoundStatus::Interrupted;
                            }
                        }
                    }
                    record.run.detail = Some(
                        "The service stopped. Existing conversations and worktrees were retained."
                            .into(),
                    );
                    for member in &mut record.run.members {
                        if !member.status.is_active() {
                            continue;
                        }
                        member.status = RunMemberStatus::Interrupted;
                        if let (Some(session), Some(turn)) = (&member.session_id, &member.turn_id) {
                            for event in crate::event_journal::read_turn(root, session, turn) {
                                if let SessionEventKind::TurnCompleted { status, .. } = event.event
                                {
                                    member.status = match status {
                                        TurnStatus::Completed => RunMemberStatus::Completed,
                                        TurnStatus::Failed => RunMemberStatus::Failed,
                                        _ => RunMemberStatus::Stopped,
                                    };
                                }
                            }
                            member.last_message = Some(
                                crate::tool_text::head_and_tail(
                                    &crate::review::reply_text(root, session, turn),
                                    16 * 1024,
                                )
                                .text,
                            );
                        }
                        member.detail = Some(
                            "The service stopped; this turn is never silently replaced.".into(),
                        );
                    }
                    record.run.version += 1;
                    record.run.updated_at_unix_ms = super::now();
                    if let Err(error) = write(root, &record) {
                        eprintln!("agentd: could not settle run: {error}");
                    }
                }
                // A gathering still in flight when the service stopped never
                // answers; say so rather than leaving it gathering forever.
                if record
                    .run
                    .gathering
                    .as_ref()
                    .is_some_and(|g| g.gathered_at_unix_ms.is_none())
                {
                    if let Some(gathering) = &mut record.run.gathering {
                        gathering.detail = Some(
                            "Gathering was interrupted by the service stopping; gather again."
                                .into(),
                        );
                    }
                    record.run.version += 1;
                    record.run.updated_at_unix_ms = super::now();
                    if let Err(error) = write(root, &record) {
                        eprintln!("agentd: could not settle gathering: {error}");
                    }
                }
                // Its evaluators stay read-only while the service runs,
                // whatever becomes of their markers.
                super::readonly::remember(
                    root,
                    record
                        .evaluator_session_ids
                        .iter()
                        .chain(&record.run.judge_session_id)
                        .chain(
                            record
                                .run
                                .gathering
                                .as_ref()
                                .and_then(|g| g.gatherer_session_id.as_ref()),
                        ),
                );
                records.insert(record.run.run_id.clone(), record);
            }
        }
        Self {
            root: root.to_owned(),
            records: Mutex::new(records),
            workers: Mutex::new(HashMap::new()),
            mutations: tokio::sync::Mutex::new(()),
        }
    }

    pub(super) fn get(&self, id: &RunId) -> Option<Record> {
        self.records.lock().expect("run lock").get(id).cloned()
    }

    pub(super) fn list(&self, params: ListRunsParams) -> Result<ListRunsResponse, (i32, String)> {
        let records = self.records.lock().expect("run lock");
        super::listing::select(records.values().map(|r| &r.run), params)
    }

    pub(super) fn insert(&self, record: Record) -> io::Result<()> {
        let mut records = self.records.lock().expect("run lock");
        write(&self.root, &record)?;
        records.insert(record.run.run_id.clone(), record);
        Ok(())
    }

    pub(super) fn update(
        &self,
        id: &RunId,
        change: impl FnOnce(&mut Record),
    ) -> io::Result<CollaborationRun> {
        let mut records = self.records.lock().expect("run lock");
        let mut record = records
            .get(id)
            .cloned()
            .ok_or_else(|| io::Error::other("run not found"))?;
        change(&mut record);
        record.run.version += 1;
        record.run.updated_at_unix_ms = super::now();
        write(&self.root, &record)?;
        let run = record.run.clone();
        records.insert(id.clone(), record);
        Ok(run)
    }

    pub(super) fn remove(&self, id: &RunId) -> io::Result<Option<CollaborationRun>> {
        let mut records = self.records.lock().expect("run lock");
        if !records.contains_key(id) {
            return Ok(None);
        }
        let target = file(&self.root, id);
        match fs::remove_file(&target) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        Ok(records.remove(id).map(|record| record.run))
    }

    pub(crate) fn workspace(&self, session: &SessionId) -> Option<AgentPath> {
        let records = self.records.lock().expect("run lock");
        records.values().find_map(|r| {
            r.run
                .members
                .iter()
                .find(|m| m.session_id.as_ref() == Some(session))
                .and_then(|m| m.worktree_path.clone())
                .and_then(|path| AgentPath::new(path).ok())
        })
    }

    pub(crate) fn launch_refusal(&self, session: &SessionId) -> Option<String> {
        self.workspace(session).filter(|p| !Path::new(p.as_str()).is_dir()).map(|_| "This run's worktree was discarded or is missing. Its conversation can be read but cannot be continued.".into())
    }

    pub(crate) fn is_reader(&self, session: &SessionId) -> bool {
        super::readonly::contains(&self.root, session)
    }

    pub(crate) fn owns_active(&self, session: &SessionId) -> bool {
        self.records.lock().expect("run lock").values().any(|r| {
            r.run.status.is_active()
                && (r.run.judge_session_id.as_ref() == Some(session)
                    || r.run
                        .members
                        .iter()
                        .any(|m| m.session_id.as_ref() == Some(session)))
        })
    }

    /// Whether an active review loop still holds `session` across checks and
    /// reviews so the next revision can continue in the same conversation.
    pub(crate) fn keeps_process(&self, session: &SessionId) -> bool {
        self.records.lock().expect("run lock").values().any(|r| {
            r.run.status.is_active()
                && r.run.review_loop.is_some()
                && r.run
                    .members
                    .iter()
                    .any(|m| m.session_id.as_ref() == Some(session))
        })
    }
}

pub(super) fn file(root: &Path, id: &RunId) -> PathBuf {
    let name: String = id
        .as_str()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    root.join(DIRECTORY).join(format!("{name}.json"))
}

fn write(root: &Path, record: &Record) -> io::Result<()> {
    let target = file(root, &record.run.run_id);
    let directory = target.parent().expect("run directory");
    fs::create_dir_all(directory)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(directory, fs::Permissions::from_mode(0o700))?;
    }
    let bytes = serde_json::to_vec(record)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(io::Error::other("run record exceeds its size limit"));
    }
    crate::atomic_file::write(&target, &bytes)
}

#[cfg(test)]
#[test]
fn run_replacement_survives_process_kills() {
    crate::state_crash_tests::file(|root, generation| {
        let record: Record = serde_json::from_value(
            serde_json::json!({"schemaVersion":1, "worktrees":{}, "run":{
                "runId":"00000000-0000-4000-8000-000000000001", "workspacePath":root,
                "task":generation.repeat(16 * 1024), "status":"completed", "members":[],
                "version":1, "createdAtUnixMs":1, "updatedAtUnixMs":1
            }}),
        )
        .unwrap();
        write(root, &record).unwrap();
        assert_eq!(
            Runs::load(root).get(&record.run.run_id).unwrap().run,
            record.run
        );
        file(root, &record.run.run_id)
    });
}
