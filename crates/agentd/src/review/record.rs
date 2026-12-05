//! Reviews, kept outside `state.json` as teams are: one file per review
//! under `reviews/`, written through on every change. A review outlives either
//! of its conversations, so the other can still find it, and goes once both
//! are gone.
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use synchord_protocol::{Review, ReviewId, ReviewStatus, SessionEventKind, SessionId, TurnStatus};

pub(crate) const DIRECTORY: &str = "reviews";
const SCHEMA_VERSION: u32 = 1;
const MAX_RECORD_BYTES: u64 = 512 * 1024;
/// Rounds one review keeps; past it, or past the record's size, the oldest
/// finished rounds are forgotten. Their requests and findings stay in the
/// conversations.
const MAX_ROUNDS: usize = 16;

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    schema_version: u32,
    review: Review,
}

pub(super) fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or_default()
}

/// Every review, loaded when the service starts; changes are written through.
pub(crate) struct Reviews {
    root: PathBuf,
    records: Mutex<HashMap<ReviewId, Review>>,
    /// Reviews whose findings are on their way back: one return at a time.
    returning: Mutex<HashSet<ReviewId>>,
}

/// A review held while its findings are returned.
pub(crate) struct Returning<'a> {
    reviews: &'a Reviews,
    review: ReviewId,
}

impl Drop for Returning<'_> {
    fn drop(&mut self) {
        self.reviews
            .returning
            .lock()
            .expect("review lock poisoned")
            .remove(&self.review);
    }
}

impl Reviews {
    /// Read every review. A round still requested or under review belonged to
    /// a service that is gone: its reviewer's journal says how it ended, and
    /// one that did not end was interrupted.
    pub(crate) fn load(root: &Path) -> Self {
        let mut records = HashMap::new();
        if let Ok(entries) = fs::read_dir(root.join(DIRECTORY)) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_none_or(|extension| extension != "json") {
                    continue;
                }
                let Some(mut review) = read(&path) else {
                    eprintln!(
                        "agentd durability warning: ignored unreadable review record {}",
                        path.display()
                    );
                    continue;
                };
                if file_path(root, &review.review_id) != path {
                    continue;
                }
                if settle_offline(root, &mut review)
                    && let Err(error) = write(root, &review)
                {
                    eprintln!("agentd durability warning: could not save a review: {error}");
                }
                records.insert(review.review_id.clone(), review);
            }
        }
        Self {
            root: root.to_path_buf(),
            records: Mutex::new(records),
            returning: Mutex::new(HashSet::new()),
        }
    }

    /// Hold `review` while its findings are returned; none while another
    /// return of it is on its way.
    pub(crate) fn claim_return(&self, review: &ReviewId) -> Option<Returning<'_>> {
        self.returning
            .lock()
            .expect("review lock poisoned")
            .insert(review.clone())
            .then(|| Returning {
                reviews: self,
                review: review.clone(),
            })
    }

    pub(crate) fn get(&self, review: &ReviewId) -> Option<Review> {
        self.records
            .lock()
            .expect("review lock poisoned")
            .get(review)
            .cloned()
    }

    /// Every review, oldest first.
    pub(crate) fn all(&self) -> Vec<Review> {
        let mut reviews: Vec<Review> = self
            .records
            .lock()
            .expect("review lock poisoned")
            .values()
            .cloned()
            .collect();
        reviews.sort_by(|left, right| {
            left.created_at_unix_ms
                .cmp(&right.created_at_unix_ms)
                .then_with(|| left.review_id.as_str().cmp(right.review_id.as_str()))
        });
        reviews
    }

    /// Keep a new review, written through.
    pub(crate) fn insert(&self, review: Review) -> io::Result<()> {
        let mut records = self.records.lock().expect("review lock poisoned");
        write(&self.root, &review)?;
        records.insert(review.review_id.clone(), review);
        Ok(())
    }

    /// Change a review and write it through; `None` for one that is gone.
    pub(crate) fn update<T>(
        &self,
        review: &ReviewId,
        change: impl FnOnce(&mut Review) -> T,
    ) -> io::Result<Option<(Review, T)>> {
        let mut records = self.records.lock().expect("review lock poisoned");
        let Some(current) = records.get(review) else {
            return Ok(None);
        };
        let mut changed = current.clone();
        let answer = change(&mut changed);
        forget_oldest_rounds(&mut changed);
        write(&self.root, &changed)?;
        records.insert(review.clone(), changed.clone());
        Ok(Some((changed, answer)))
    }
}

/// A round the service did not see end, settled from its reviewer's journal.
/// True when anything changed.
fn settle_offline(root: &Path, review: &mut Review) -> bool {
    let mut changed = false;
    for round in &mut review.rounds {
        if !round.status.is_active() {
            continue;
        }
        let (status, detail) = match &round.request_turn_id {
            Some(turn) => ended_offline(
                root,
                &review.reviewer_session_id,
                turn,
                (
                    ReviewStatus::Interrupted,
                    Some("The Synchord service stopped while the reviewer worked.".to_owned()),
                ),
            ),
            None => (
                ReviewStatus::Interrupted,
                Some(
                    "The Synchord service stopped before the request reached the reviewer."
                        .to_owned(),
                ),
            ),
        };
        round.status = status;
        round.detail = detail;
        round.finished_at_unix_ms = Some(now_unix_ms());
        changed = true;
    }
    changed
}

/// How a reviewer's turn ended, as its journal records it; `fallback` when
/// the journal has no end for it.
pub(super) fn ended_offline(
    root: &Path,
    reviewer: &SessionId,
    turn: &synchord_protocol::TurnId,
    fallback: (ReviewStatus, Option<String>),
) -> (ReviewStatus, Option<String>) {
    let mut outcome = fallback;
    for event in crate::event_journal::read_turn(root, reviewer, turn) {
        match event.event {
            SessionEventKind::TurnCompleted {
                status,
                stop_reason,
            } => {
                outcome = match status {
                    TurnStatus::Completed => (ReviewStatus::FindingsReady, None),
                    TurnStatus::Failed => (ReviewStatus::Failed, Some(stop_reason)),
                    _ => (ReviewStatus::Stopped, None),
                };
            }
            SessionEventKind::AgentExited { .. } => {
                outcome = (
                    ReviewStatus::Failed,
                    Some("The reviewer's Agent process exited.".to_owned()),
                );
            }
            _ => {}
        }
    }
    outcome
}

/// Keep at most `MAX_ROUNDS` in a record of at most `MAX_RECORD_BYTES`,
/// forgetting the oldest finished rounds first.
fn forget_oldest_rounds(review: &mut Review) {
    let oversized = |review: &Review| {
        serde_json::to_vec(review).is_ok_and(|bytes| bytes.len() as u64 > MAX_RECORD_BYTES - 1024)
    };
    while review.rounds.len() > MAX_ROUNDS || (review.rounds.len() > 1 && oversized(review)) {
        let Some(oldest) = review
            .rounds
            .iter()
            .position(|round| !round.status.is_active())
        else {
            break;
        };
        review.rounds.remove(oldest);
    }
}

fn file_path(root: &Path, review: &ReviewId) -> PathBuf {
    // An id is a UUID Synchord made, but one read from a file is checked.
    let name: String = review
        .as_str()
        .chars()
        .filter(|character| character.is_ascii_alphanumeric() || *character == '-')
        .collect();
    root.join(DIRECTORY).join(format!("{name}.json"))
}

fn read(path: &Path) -> Option<Review> {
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
    (record.schema_version == SCHEMA_VERSION).then_some(record.review)
}

/// Write to a private temporary file and rename it over the record, so a
/// crash leaves the old record or the new one, never half of one.
fn write(root: &Path, review: &Review) -> io::Result<()> {
    let target = file_path(root, &review.review_id);
    let directory = target.parent().expect("review directory");
    fs::create_dir_all(directory)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(directory, fs::Permissions::from_mode(0o700))?;
    }
    let bytes = serde_json::to_vec(&Record {
        schema_version: SCHEMA_VERSION,
        review: review.clone(),
    })?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err(io::Error::other("the review record exceeds its size limit"));
    }
    crate::atomic_file::write(&target, &bytes)
}

/// Forget the reviews whose conversations are both gone. One that still has
/// either stays, so that conversation can find its other side's record.
pub(crate) fn prune_except(root: &Path, retained: &[SessionId]) -> io::Result<()> {
    let directory = root.join(DIRECTORY);
    if !directory.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        if !entry.file_type()?.is_file()
            || path.extension().is_none_or(|extension| extension != "json")
        {
            continue;
        }
        // An unreadable record is left for a service that can read it.
        if read(&path).is_some_and(|review| {
            !retained.contains(&review.implementer_session_id)
                && !retained.contains(&review.reviewer_session_id)
        }) {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use synchord_protocol::{AgentKind, ReviewEvidence, ReviewRound};

    pub(crate) fn review(status: ReviewStatus) -> Review {
        Review {
            review_id: ReviewId::new(),
            implementer_session_id: SessionId::new(),
            implementer_agent: AgentKind::Codex,
            reviewer_session_id: SessionId::new(),
            reviewer_agent: AgentKind::Claude,
            workspace_path: "/work".to_owned(),
            created_at_unix_ms: 1,
            rounds: vec![ReviewRound {
                round: 1,
                status,
                brief: "Check it.".to_owned(),
                evidence: ReviewEvidence::default(),
                requested_at_unix_ms: 1,
                request_turn_id: None,
                finished_at_unix_ms: None,
                detail: None,
                returned_turn_id: None,
                returned_at_unix_ms: None,
                returned_stale: false,
            }],
        }
    }

    #[test]
    fn a_review_survives_a_restart_and_a_round_that_was_working_is_settled() {
        let root = tempfile::tempdir().unwrap();
        let reviews = Reviews::load(root.path());
        let (working, finished) = (
            review(ReviewStatus::Reviewing),
            review(ReviewStatus::FindingsReady),
        );
        let (working_id, finished_id) = (working.review_id.clone(), finished.review_id.clone());
        reviews.insert(working).unwrap();
        reviews.insert(finished).unwrap();

        let reloaded = Reviews::load(root.path());
        // Its request never reached a turn: interrupted, and said why.
        let settled = reloaded.get(&working_id).unwrap();
        assert_eq!(settled.rounds[0].status, ReviewStatus::Interrupted);
        assert!(settled.rounds[0].detail.is_some());
        assert!(settled.rounds[0].finished_at_unix_ms.is_some());
        assert_eq!(
            reloaded.get(&finished_id).unwrap().rounds[0].status,
            ReviewStatus::FindingsReady
        );
        // Written back, so a second restart reads the same.
        assert_eq!(
            Reviews::load(root.path()).get(&working_id).unwrap().rounds[0].status,
            ReviewStatus::Interrupted
        );
        assert_eq!(reloaded.all().len(), 2);
    }

    #[test]
    fn an_update_is_written_through_and_a_missing_review_is_none() {
        let root = tempfile::tempdir().unwrap();
        let reviews = Reviews::load(root.path());
        let kept = review(ReviewStatus::Requested);
        let id = kept.review_id.clone();
        reviews.insert(kept).unwrap();
        let (changed, answer) = reviews
            .update(&id, |review| {
                review.rounds[0].status = ReviewStatus::Reviewing;
                7
            })
            .unwrap()
            .unwrap();
        assert_eq!(answer, 7);
        assert_eq!(changed.rounds[0].status, ReviewStatus::Reviewing);
        // What another service would read: the file, not the memory.
        let stored = read(&file_path(root.path(), &id)).unwrap();
        assert_eq!(stored.rounds[0].status, ReviewStatus::Reviewing);
        assert!(reviews.update(&ReviewId::new(), |_| ()).unwrap().is_none());
    }

    #[test]
    fn old_finished_rounds_are_forgotten_before_a_working_one() {
        let mut kept = review(ReviewStatus::Reviewing);
        let template = kept.rounds[0].clone();
        for round in 2..=(MAX_ROUNDS as u32 + 1) {
            kept.rounds.push(ReviewRound {
                round,
                status: ReviewStatus::FindingsReady,
                ..template.clone()
            });
        }
        forget_oldest_rounds(&mut kept);
        assert_eq!(kept.rounds.len(), MAX_ROUNDS);
        assert_eq!(kept.rounds[0].round, 1);
        assert_eq!(kept.rounds[1].round, 3);
    }

    #[test]
    fn a_review_is_returned_once_at_a_time() {
        let root = tempfile::tempdir().unwrap();
        let reviews = Reviews::load(root.path());
        let (first, second) = (ReviewId::new(), ReviewId::new());
        let held = reviews.claim_return(&first).unwrap();
        assert!(reviews.claim_return(&first).is_none());
        assert!(reviews.claim_return(&second).is_some());
        drop(held);
        assert!(reviews.claim_return(&first).is_some());
    }

    #[test]
    fn a_review_goes_once_both_of_its_conversations_are_gone() {
        let root = tempfile::tempdir().unwrap();
        let reviews = Reviews::load(root.path());
        let (both, one, none) = (
            review(ReviewStatus::FindingsReady),
            review(ReviewStatus::FindingsReady),
            review(ReviewStatus::FindingsReady),
        );
        let retained = vec![
            both.implementer_session_id.clone(),
            both.reviewer_session_id.clone(),
            one.reviewer_session_id.clone(),
        ];
        let ids = [
            both.review_id.clone(),
            one.review_id.clone(),
            none.review_id.clone(),
        ];
        for review in [both, one, none] {
            reviews.insert(review).unwrap();
        }
        prune_except(root.path(), &retained).unwrap();
        let reloaded = Reviews::load(root.path());
        assert!(reloaded.get(&ids[0]).is_some());
        assert!(reloaded.get(&ids[1]).is_some());
        assert!(reloaded.get(&ids[2]).is_none());
    }
}

#[cfg(test)]
#[test]
fn review_replacement_survives_process_kills() {
    crate::state_crash_tests::file(|root, generation| {
        let review: Review = serde_json::from_value(serde_json::json!({
            "reviewId":"00000000-0000-4000-8000-000000000001",
            "implementerSessionId":"00000000-0000-4000-8000-000000000002", "implementerAgent":"codex",
            "reviewerSessionId":"00000000-0000-4000-8000-000000000003", "reviewerAgent":"claude",
            "workspacePath":root, "createdAtUnixMs":if generation == "old" {1} else {2}, "rounds":[]
        })).unwrap();
        write(root, &review).unwrap();
        let path = file_path(root, &review.review_id);
        assert_eq!(read(&path).unwrap(), review);
        path
    });
}
