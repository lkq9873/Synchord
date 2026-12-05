//! A lead's team, kept outside `state.json`: older schema-v1 services deny
//! unknown index fields and would quarantine the whole index, the same
//! reason native origins are kept apart.
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use synchord_protocol::{
    AgentKind, SessionId, TeamHead, TeamHeadMerge, TeamHeadStatus, TeamLink, TeamSettings, TurnId,
};
use tokio::sync::watch;

use super::isolation::HeadWorktree;

pub(crate) const DIRECTORY: &str = "teams";
const SCHEMA_VERSION: u32 = 1;
const MAX_RECORD_BYTES: u64 = 256 * 1024;
/// Heads one record keeps. Beyond it the oldest finished heads are forgotten;
/// their conversations stay.
const MAX_HEADS: usize = 64;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Record {
    schema_version: u32,
    pub(super) lead_session_id: SessionId,
    pub(super) settings: TeamSettings,
    /// The Codex thread that started with the team tool in its catalog.
    /// Codex keeps a thread's tools for life, so only that thread can lead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) tool_thread: Option<String>,
    /// The last handle number given out, so handles are never reused.
    #[serde(default)]
    pub(super) handles_issued: u32,
    /// The settings a block lead's team note last told it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) briefed: Option<TeamSettings>,
    #[serde(default)]
    pub(super) heads: Vec<HeadRecord>,
}

impl Record {
    fn new(lead: &SessionId) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            lead_session_id: lead.clone(),
            settings: TeamSettings::default(),
            tool_thread: None,
            handles_issued: 0,
            briefed: None,
            heads: Vec::new(),
        }
    }

    pub(super) fn head(&self, handle: &str) -> Option<&HeadRecord> {
        self.heads.iter().find(|head| head.handle == handle)
    }

    pub(super) fn active(&self) -> usize {
        self.heads
            .iter()
            .filter(|head| head.status.is_active())
            .count()
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct HeadRecord {
    pub(super) handle: String,
    pub(super) session_id: SessionId,
    pub(super) agent: AgentKind,
    pub(super) title: String,
    pub(super) status: TeamHeadStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) brief_turn_id: Option<TurnId>,
    pub(super) started_at_unix_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) finished_at_unix_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) detail: Option<String>,
    /// Its report has reached the lead through `wait`.
    #[serde(default)]
    pub(super) collected: bool,
    /// Its own worktree, while it exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) worktree: Option<HeadWorktree>,
    /// What its worktree brought back into the lead's checkout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) merged: Option<TeamHeadMerge>,
    /// Result of the project's opt-in worktree setup command when the head's
    /// worktree was created.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) setup: Option<synchord_protocol::WorktreeSetupResult>,
    /// In records of earlier builds only: why
    /// the setup command was held back. Read, so that they still open, and
    /// dropped.
    #[serde(default, rename = "setupSkipped", skip_serializing)]
    pub(super) _setup_skipped: serde::de::IgnoredAny,
    /// The member it is, such as `muse-2`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) member: Option<String>,
    /// The model and effort it started on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) reasoning_effort: Option<String>,
    /// The permission mode it started in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) permission_mode: Option<String>,
    /// The lead's turn whose reply asked for it, for a lead by block.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) lead_turn_id: Option<TurnId>,
}

impl HeadRecord {
    pub(super) fn view(&self, live: bool) -> TeamHead {
        TeamHead {
            handle: self.handle.clone(),
            session_id: self.session_id.clone(),
            agent: self.agent,
            title: self.title.clone(),
            status: self.status,
            brief_turn_id: self.brief_turn_id.clone(),
            started_at_unix_ms: self.started_at_unix_ms,
            finished_at_unix_ms: self.finished_at_unix_ms,
            detail: self.detail.clone(),
            live,
            worktree: self.worktree.as_ref().map(|worktree| worktree.path.clone()),
            merged: self.merged.clone(),
            setup: self
                .setup
                .clone()
                .or_else(|| self.worktree.as_ref().and_then(|w| w.setup.clone())),
            member: self.member.clone(),
            model: self.model.clone(),
            reasoning_effort: self.reasoning_effort.clone(),
            permission_mode: self.permission_mode.clone(),
            lead_turn_id: self.lead_turn_id.clone(),
        }
    }

    pub(super) fn finish(&mut self, status: TeamHeadStatus, detail: Option<String>) {
        self.status = status;
        self.finished_at_unix_ms = Some(now_unix_ms());
        if detail.is_some() {
            self.detail = detail;
        }
    }
}

pub(super) fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or_default()
}

/// Why a member cannot take a part now.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Busy {
    /// Working on the head with this handle.
    Working(String),
    /// Its head is being started.
    Starting,
}

/// Every lead's record, loaded when the service starts. Changes are written
/// through at once; `changed` wakes whoever waits on a head.
pub(crate) struct Teams {
    root: PathBuf,
    records: Mutex<HashMap<SessionId, Record>>,
    /// The members being started, by lead, busy before their head exists.
    starting: Mutex<HashMap<SessionId, Vec<String>>>,
    /// Heads whose kept worktree is being merged back on request.
    merging: Mutex<HashSet<SessionId>>,
    changed: watch::Sender<u64>,
}

/// A head held while its kept worktree is merged back: its Agent does not
/// start in the worktree meanwhile, and no second merge begins.
pub(super) struct MergeHold<'a> {
    teams: &'a Teams,
    head: SessionId,
}

impl Drop for MergeHold<'_> {
    fn drop(&mut self) {
        self.teams
            .merging
            .lock()
            .expect("team lock poisoned")
            .remove(&self.head);
    }
}

/// A member held busy while its head is being started.
pub(super) struct Reservation<'a> {
    teams: &'a Teams,
    lead: SessionId,
    member: String,
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        let mut starting = self.teams.starting.lock().expect("team lock poisoned");
        if let Some(members) = starting.get_mut(&self.lead) {
            members.retain(|member| member != &self.member);
            if members.is_empty() {
                starting.remove(&self.lead);
            }
        }
    }
}

impl Teams {
    /// Read every record. A head still starting or running belonged to a
    /// service that is gone, so it is interrupted.
    pub(crate) fn load(root: &Path) -> Self {
        let mut records = HashMap::new();
        if let Ok(entries) = fs::read_dir(root.join(DIRECTORY)) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_none_or(|extension| extension != "json") {
                    continue;
                }
                let Some(mut record) = read(&path) else {
                    eprintln!(
                        "agentd durability warning: ignored unreadable team record {}",
                        path.display()
                    );
                    continue;
                };
                if file_path(root, &record.lead_session_id) != path {
                    continue;
                }
                let mut interrupted = false;
                for head in &mut record.heads {
                    if head.status.is_active() {
                        let mut detail =
                            "The Synchord service stopped while this member was working."
                                .to_owned();
                        if let Some(worktree) = &head.worktree {
                            detail.push(' ');
                            detail.push_str(&super::kept::kept_note(&worktree.path));
                        }
                        head.finish(TeamHeadStatus::Interrupted, Some(detail));
                        interrupted = true;
                    }
                }
                if interrupted && let Err(error) = write(root, &record) {
                    eprintln!("agentd durability warning: could not save a team record: {error}");
                }
                records.insert(record.lead_session_id.clone(), record);
            }
        }
        Self {
            root: root.to_path_buf(),
            records: Mutex::new(records),
            starting: Mutex::new(HashMap::new()),
            merging: Mutex::new(HashSet::new()),
            changed: watch::channel(0).0,
        }
    }

    pub(super) fn record(&self, lead: &SessionId) -> Option<Record> {
        self.records
            .lock()
            .expect("team lock poisoned")
            .get(lead)
            .cloned()
    }

    pub(crate) fn record_exists(&self, lead: &SessionId) -> bool {
        self.records
            .lock()
            .expect("team lock poisoned")
            .contains_key(lead)
    }

    pub(crate) fn settings(&self, lead: &SessionId) -> TeamSettings {
        self.record(lead)
            .map(|record| record.settings)
            .unwrap_or_default()
    }

    /// Change a lead's record, creating it if needed, and write it through.
    pub(super) fn update<T>(
        &self,
        lead: &SessionId,
        change: impl FnOnce(&mut Record) -> T,
    ) -> io::Result<T> {
        let answer = {
            let mut records = self.records.lock().expect("team lock poisoned");
            let mut record = records
                .get(lead)
                .cloned()
                .unwrap_or_else(|| Record::new(lead));
            let answer = change(&mut record);
            forget_oldest(&mut record);
            write(&self.root, &record)?;
            records.insert(lead.clone(), record);
            answer
        };
        self.changed.send_modify(|generation| *generation += 1);
        Ok(answer)
    }

    /// Change one head of whichever lead it belongs to.
    pub(super) fn update_head<T>(
        &self,
        head: &SessionId,
        change: impl FnOnce(&mut HeadRecord) -> T,
    ) -> io::Result<Option<(SessionId, T)>> {
        let Some(lead) = self.lead_of(head) else {
            return Ok(None);
        };
        self.update(&lead, |record| {
            record
                .heads
                .iter_mut()
                .find(|entry| &entry.session_id == head)
                .map(change)
        })
        .map(|answer| answer.map(|answer| (lead, answer)))
    }

    pub(crate) fn set_settings(&self, lead: &SessionId, settings: TeamSettings) -> io::Result<()> {
        self.update(lead, |record| record.settings = settings)
    }

    /// Record the Codex thread that started with the team tool.
    pub(crate) fn set_tool_thread(&self, lead: &SessionId, thread: String) -> io::Result<()> {
        self.update(lead, |record| record.tool_thread = Some(thread))
    }

    pub(crate) fn remove(&self, lead: &SessionId) {
        self.records
            .lock()
            .expect("team lock poisoned")
            .remove(lead);
        let _ = fs::remove_file(file_path(&self.root, lead));
        self.changed.send_modify(|generation| *generation += 1);
    }

    /// A head's lead, handle and worktree, if it has a worktree.
    pub(super) fn head_worktree(
        &self,
        head: &SessionId,
    ) -> Option<(SessionId, String, HeadWorktree)> {
        self.records
            .lock()
            .expect("team lock poisoned")
            .values()
            .find_map(|record| {
                let entry = record
                    .heads
                    .iter()
                    .find(|entry| &entry.session_id == head)?;
                Some((
                    record.lead_session_id.clone(),
                    entry.handle.clone(),
                    entry.worktree.clone()?,
                ))
            })
    }

    /// Whether `session` is a head whose worktree was merged back and
    /// removed.
    pub(crate) fn merged_head(&self, session: &SessionId) -> bool {
        self.records
            .lock()
            .expect("team lock poisoned")
            .values()
            .flat_map(|record| record.heads.iter())
            .any(|head| {
                &head.session_id == session && head.merged.is_some() && head.worktree.is_none()
            })
    }

    /// Every head worktree the records know.
    pub(crate) fn worktree_paths(&self) -> Vec<String> {
        self.records
            .lock()
            .expect("team lock poisoned")
            .values()
            .flat_map(|record| record.heads.iter())
            .filter_map(|head| head.worktree.as_ref().map(|worktree| worktree.path.clone()))
            .collect()
    }

    /// The lead that started `session` as a head.
    pub(crate) fn lead_of(&self, session: &SessionId) -> Option<SessionId> {
        self.records
            .lock()
            .expect("team lock poisoned")
            .values()
            .find(|record| record.heads.iter().any(|head| &head.session_id == session))
            .map(|record| record.lead_session_id.clone())
    }

    /// Two different conversations are teammates when one leads the other or
    /// both are heads of one lead.
    pub(crate) fn teammates(&self, first: &SessionId, second: &SessionId) -> bool {
        let team = |session: &SessionId| self.lead_of(session).unwrap_or_else(|| session.clone());
        first != second && team(first) == team(second)
    }

    /// Every head's link to its lead, for the conversation list.
    pub(crate) fn links(&self) -> HashMap<SessionId, TeamLink> {
        self.records
            .lock()
            .expect("team lock poisoned")
            .values()
            .flat_map(|record| {
                record.heads.iter().map(|head| {
                    (
                        head.session_id.clone(),
                        TeamLink {
                            lead_session_id: record.lead_session_id.clone(),
                            handle: head.handle.clone(),
                        },
                    )
                })
            })
            .collect()
    }

    /// Whether members this lead started are starting or at work: it must
    /// keep its Agent process to take their reports.
    pub(crate) fn working(&self, lead: &SessionId) -> bool {
        let active = self
            .records
            .lock()
            .expect("team lock poisoned")
            .get(lead)
            .map(Record::active)
            .unwrap_or(0);
        active > 0
            || self
                .starting
                .lock()
                .expect("team lock poisoned")
                .get(lead)
                .is_some_and(|starting| !starting.is_empty())
    }

    /// Whether `member` could take a part now.
    pub(super) fn free(&self, lead: &SessionId, member: &str) -> bool {
        let working =
            self.records
                .lock()
                .expect("team lock poisoned")
                .get(lead)
                .is_some_and(|record| {
                    record.heads.iter().any(|head| {
                        head.status.is_active() && head.member.as_deref() == Some(member)
                    })
                });
        !working
            && !self
                .starting
                .lock()
                .expect("team lock poisoned")
                .get(lead)
                .is_some_and(|starting| starting.iter().any(|name| name == member))
    }

    /// Hold `member` busy while its head starts, or say what it is doing: a
    /// member works on one part at a time.
    pub(super) fn reserve(&self, lead: &SessionId, member: &str) -> Result<Reservation<'_>, Busy> {
        let records = self.records.lock().expect("team lock poisoned");
        let mut starting = self.starting.lock().expect("team lock poisoned");
        if let Some(head) = records.get(lead).and_then(|record| {
            record
                .heads
                .iter()
                .find(|head| head.status.is_active() && head.member.as_deref() == Some(member))
        }) {
            return Err(Busy::Working(head.handle.clone()));
        }
        let members = starting.entry(lead.clone()).or_default();
        if members.iter().any(|starting| starting == member) {
            return Err(Busy::Starting);
        }
        members.push(member.to_owned());
        Ok(Reservation {
            teams: self,
            lead: lead.clone(),
            member: member.to_owned(),
        })
    }

    pub(super) fn subscribe(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    /// Hold `head` for merging its kept worktree back, unless a merge of it
    /// is already under way.
    pub(super) fn hold_for_merge(&self, head: &SessionId) -> Option<MergeHold<'_>> {
        self.merging
            .lock()
            .expect("team lock poisoned")
            .insert(head.clone())
            .then(|| MergeHold {
                teams: self,
                head: head.clone(),
            })
    }

    /// Whether `session` is a head whose kept worktree is being merged back.
    pub(crate) fn merging(&self, session: &SessionId) -> bool {
        self.merging
            .lock()
            .expect("team lock poisoned")
            .contains(session)
    }
}

/// Keep at most `MAX_HEADS`, forgetting the oldest finished ones whose
/// worktrees are no longer kept.
fn forget_oldest(record: &mut Record) {
    while record.heads.len() > MAX_HEADS {
        let Some(oldest) = record
            .heads
            .iter()
            .position(|head| !head.status.is_active() && head.worktree.is_none())
        else {
            break;
        };
        record.heads.remove(oldest);
    }
}

fn file_path(root: &Path, lead: &SessionId) -> PathBuf {
    root.join(DIRECTORY).join(format!(
        "{}.json",
        crate::event_journal::encoded_session_id(lead)
    ))
}

fn read(path: &Path) -> Option<Record> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(MAX_RECORD_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return None;
    }
    let record: Record = serde_json::from_slice(&bytes).ok()?;
    (record.schema_version == SCHEMA_VERSION).then_some(record)
}

/// Write to a private temporary file and rename it over the record, so a
/// crash leaves the old record or the new one, never half of one.
fn write(root: &Path, record: &Record) -> io::Result<()> {
    let target = file_path(root, &record.lead_session_id);
    let directory = target.parent().expect("team directory");
    fs::create_dir_all(directory)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(directory, fs::Permissions::from_mode(0o700))?;
    }
    let bytes = serde_json::to_vec(record)?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err(io::Error::other("the team record exceeds its size limit"));
    }
    crate::atomic_file::write(&target, &bytes)
}

/// Remove the records of leads that are gone. Their heads' conversations are
/// ordinary conversations and stay.
/// Forget the records of leads that are gone, except one that still knows
/// a retained head's own worktree: the head's conversation outlives
/// its lead, and so does the way to find and remove its worktree.
pub(crate) fn prune_except(root: &Path, retained: &[SessionId]) -> io::Result<()> {
    let directory = root.join(DIRECTORY);
    if !directory.exists() {
        return Ok(());
    }
    let keep = retained
        .iter()
        .map(|id| file_path(root, id))
        .collect::<std::collections::HashSet<_>>();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_file()
            && path
                .extension()
                .is_some_and(|extension| extension == "json")
            && !keep.contains(&path)
            && !read(&path).is_some_and(|record| {
                record
                    .heads
                    .iter()
                    .any(|head| head.worktree.is_some() && retained.contains(&head.session_id))
            })
        {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}

/// A head record for other modules' tests.
#[cfg(test)]
pub(super) mod tests_support {
    use super::*;

    pub(in crate::team) fn head(handle: &str) -> HeadRecord {
        HeadRecord {
            handle: handle.to_owned(),
            session_id: SessionId::new(),
            agent: AgentKind::Codex,
            title: "Title".to_owned(),
            status: TeamHeadStatus::Completed,
            brief_turn_id: None,
            started_at_unix_ms: 1,
            finished_at_unix_ms: Some(2),
            detail: None,
            collected: false,
            worktree: None,
            merged: None,
            setup: None,
            _setup_skipped: Default::default(),
            member: None,
            model: None,
            reasoning_effort: None,
            permission_mode: None,
            lead_turn_id: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head(handle: &str, status: TeamHeadStatus) -> HeadRecord {
        HeadRecord {
            handle: handle.to_owned(),
            session_id: SessionId::new(),
            agent: AgentKind::Muse,
            title: "Title".to_owned(),
            status,
            brief_turn_id: None,
            started_at_unix_ms: 1,
            finished_at_unix_ms: None,
            detail: None,
            collected: false,
            worktree: None,
            merged: None,
            setup: None,
            _setup_skipped: Default::default(),
            member: None,
            model: None,
            reasoning_effort: None,
            permission_mode: None,
            lead_turn_id: None,
        }
    }

    #[test]
    fn a_record_survives_a_restart_and_its_running_heads_are_interrupted() {
        let root = tempfile::tempdir().unwrap();
        let lead = SessionId::new();
        let teams = Teams::load(root.path());
        let (running, finished) = (
            head("h1", TeamHeadStatus::Running),
            head("h2", TeamHeadStatus::Completed),
        );
        let running_id = running.session_id.clone();
        teams
            .update(&lead, |record| {
                record.settings.enabled = true;
                record.heads.push(running);
                record.heads.push(finished);
            })
            .unwrap();
        assert!(teams.teammates(&lead, &running_id));

        let reloaded = Teams::load(root.path());
        let record = reloaded.record(&lead).unwrap();
        assert!(record.settings.enabled);
        assert_eq!(record.heads[0].status, TeamHeadStatus::Interrupted);
        assert!(record.heads[0].detail.is_some());
        assert_eq!(record.heads[1].status, TeamHeadStatus::Completed);
        assert_eq!(reloaded.lead_of(&running_id), Some(lead.clone()));
        assert_eq!(reloaded.links()[&running_id].handle, "h1");
        // Written back, so a second restart reads the same.
        assert_eq!(
            Teams::load(root.path()).record(&lead).unwrap().heads[0].status,
            TeamHeadStatus::Interrupted
        );
    }

    #[test]
    fn only_a_lead_and_its_own_heads_are_teammates() {
        let root = tempfile::tempdir().unwrap();
        let teams = Teams::load(root.path());
        let (lead, other) = (SessionId::new(), SessionId::new());
        let (first, second) = (
            head("h1", TeamHeadStatus::Running),
            head("h2", TeamHeadStatus::Running),
        );
        let (first_id, second_id) = (first.session_id.clone(), second.session_id.clone());
        teams
            .update(&lead, |record| record.heads.extend([first, second]))
            .unwrap();
        assert!(teams.teammates(&first_id, &second_id));
        assert!(teams.teammates(&second_id, &lead));
        assert!(!teams.teammates(&lead, &lead));
        assert!(!teams.teammates(&lead, &other));
        assert!(!teams.teammates(&first_id, &other));
    }

    /// A member works on one part at a time: busy while its head starts and
    /// while it works, free once it finished.
    #[test]
    fn a_member_takes_one_part_at_a_time() {
        let root = tempfile::tempdir().unwrap();
        let teams = Teams::load(root.path());
        let lead = SessionId::new();
        teams
            .update(&lead, |record| {
                let mut working = head("h1", TeamHeadStatus::Running);
                working.member = Some("muse-1".to_owned());
                record.heads.push(working);
            })
            .unwrap();
        assert_eq!(
            teams.reserve(&lead, "muse-1").err(),
            Some(Busy::Working("h1".to_owned()))
        );
        let held = teams.reserve(&lead, "muse-2").unwrap();
        assert!(teams.working(&lead));
        assert_eq!(teams.reserve(&lead, "muse-2").err(), Some(Busy::Starting));
        drop(held);
        assert!(teams.reserve(&lead, "muse-2").is_ok());
        teams
            .update(&lead, |record| {
                record.heads[0].status = TeamHeadStatus::Completed
            })
            .unwrap();
        assert!(teams.reserve(&lead, "muse-1").is_ok());
    }

    /// A head is merged back once at a time, and held while it is.
    #[test]
    fn a_head_is_held_while_its_worktree_is_merged_back() {
        let root = tempfile::tempdir().unwrap();
        let teams = Teams::load(root.path());
        let head = SessionId::new();
        let hold = teams.hold_for_merge(&head).unwrap();
        assert!(teams.merging(&head));
        assert!(teams.hold_for_merge(&head).is_none());
        assert!(!teams.merging(&SessionId::new()));
        drop(hold);
        assert!(!teams.merging(&head));
        assert!(teams.hold_for_merge(&head).is_some());
    }

    #[test]
    fn old_finished_heads_are_forgotten_before_running_ones() {
        let mut record = Record::new(&SessionId::new());
        record.heads.push(head("h0", TeamHeadStatus::Running));
        for index in 1..=MAX_HEADS {
            record
                .heads
                .push(head(&format!("h{index}"), TeamHeadStatus::Completed));
        }
        forget_oldest(&mut record);
        assert_eq!(record.heads.len(), MAX_HEADS);
        assert_eq!(record.heads[0].handle, "h0");
        assert_eq!(record.heads[1].handle, "h2");
    }

    /// A stopped member keeps its worktree until the
    /// person merges it or deletes its conversation; the sixty-fifth member
    /// of the lead forgets it all the same. Its worktree is then known to no
    /// record (nothing removes it, not even deleting its conversation), and
    /// `team::launch_workspace` opens its conversation in the lead's
    /// checkout instead.
    #[test]
    fn review15_a_finished_head_is_not_forgotten_while_its_worktree_is_kept() {
        let root = tempfile::tempdir().unwrap();
        let teams = Teams::load(root.path());
        let lead = SessionId::new();
        let mut kept = head("h1", TeamHeadStatus::Stopped);
        kept.worktree = Some(HeadWorktree {
            repository: "/repository".to_owned(),
            path: "/state/team-worktrees/1".to_owned(),
            workspace: "/state/team-worktrees/1".to_owned(),
            base: "0000000000000000000000000000000000000000".to_owned(),
            setup: None,
        });
        let session = kept.session_id.clone();
        teams
            .update(&lead, |record| {
                record.heads.push(kept);
                for index in 2..=MAX_HEADS + 1 {
                    record
                        .heads
                        .push(head(&format!("h{index}"), TeamHeadStatus::Completed));
                }
            })
            .unwrap();
        assert_eq!(teams.record(&lead).unwrap().heads.len(), MAX_HEADS);
        assert!(
            teams.head_worktree(&session).is_some(),
            "the member's kept worktree is no longer known to its team"
        );
        assert_eq!(teams.worktree_paths(), ["/state/team-worktrees/1"]);
    }

    #[test]
    fn records_of_leads_that_are_gone_are_pruned() {
        let root = tempfile::tempdir().unwrap();
        let teams = Teams::load(root.path());
        let (kept, gone) = (SessionId::new(), SessionId::new());
        teams.update(&kept, |_| ()).unwrap();
        teams.update(&gone, |_| ()).unwrap();
        prune_except(root.path(), std::slice::from_ref(&kept)).unwrap();
        let reloaded = Teams::load(root.path());
        assert!(reloaded.record(&kept).is_some());
        assert!(reloaded.record(&gone).is_none());
    }
}

#[cfg(test)]
#[test]
fn team_replacement_survives_process_kills() {
    crate::state_crash_tests::file(|root, generation| {
        let id = serde_json::from_str("\"00000000-0000-4000-8000-000000000001\"").unwrap();
        let mut record = Record::new(&id);
        record.tool_thread = Some(generation.repeat(16 * 1024));
        write(root, &record).unwrap();
        let path = file_path(root, &id);
        assert_eq!(read(&path).unwrap().tool_thread, record.tool_thread);
        path
    });
}
