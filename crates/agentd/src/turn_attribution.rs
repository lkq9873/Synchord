use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use base64::Engine;
use serde::{Deserialize, Serialize};
use synchord_protocol::{
    AgentPath, GetTurnFileAttributionResponse, GitFileChange, RelPath, SessionId,
    TurnFileAttributionScope, TurnFileChange, TurnId, TurnStatus,
};

use crate::session::SessionHandle;

/// Each conversation's per-turn file changes, beside the index.
pub(crate) const DIRECTORY: &str = "turn-changes";

const MAX_CHANGES: usize = 512;
const MAX_RECORD_BYTES: u64 = 1024 * 1024;

pub(crate) struct Baseline {
    snapshot: GitSnapshot,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    schema_version: u32,
    scope: TurnFileAttributionScope,
    baseline_revision: String,
    final_revision: String,
    changes: Vec<TurnFileChange>,
    truncated: bool,
}

struct GitSnapshot {
    head: Option<String>,
    revision: String,
    files: HashMap<RelPath, FileState>,
}

struct FileState {
    status: String,
    fingerprint: String,
}

pub(crate) async fn capture(workspace: &AgentPath) -> Option<Baseline> {
    capture_snapshot(workspace)
        .await
        .map(|snapshot| Baseline { snapshot })
}

pub(crate) fn track(
    state_root: PathBuf,
    session_id: SessionId,
    turn_id: TurnId,
    workspace: AgentPath,
    session: SessionHandle,
    baseline: Baseline,
) {
    tokio::spawn(async move {
        loop {
            let snapshot = session.snapshot().await;
            let status = snapshot
                .turns
                .iter()
                .find(|turn| turn.turn_id == turn_id)
                .map(|turn| turn.status.clone());
            if status.is_some_and(|status| status != TurnStatus::Running) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let Some(final_snapshot) = capture_snapshot(&workspace).await else {
            return;
        };
        let managed = crate::worktree::is_managed_workspace(&state_root, &workspace);
        let committed_paths = match (
            baseline.snapshot.head.as_deref(),
            final_snapshot.head.as_deref(),
        ) {
            (Some(before), Some(after)) if before != after => {
                crate::git::changed_paths_between(workspace.as_str().into(), before, after)
                    .await
                    .unwrap_or_default()
            }
            _ => Vec::new(),
        };
        let record = compare(
            baseline.snapshot,
            final_snapshot,
            if managed {
                TurnFileAttributionScope::ManagedWorktreeWindow
            } else {
                TurnFileAttributionScope::WorkspaceWindow
            },
            committed_paths,
        );
        if let Err(error) = persist(&state_root, &session_id, &turn_id, &record) {
            eprintln!("failed to persist turn file attribution: {error}");
        }
    });
}

pub(crate) fn read(
    state_root: &Path,
    session_id: &SessionId,
    turn_id: &TurnId,
) -> Result<GetTurnFileAttributionResponse, String> {
    let path = record_path(state_root, session_id, turn_id);
    if !path.exists() {
        return Ok(GetTurnFileAttributionResponse {
            available: false,
            scope: None,
            baseline_revision: None,
            final_revision: None,
            changes: Vec::new(),
            truncated: false,
        });
    }
    let metadata = fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
    if !metadata.file_type().is_file() || metadata.len() > MAX_RECORD_BYTES {
        return Err("turn file attribution record is invalid or oversized".into());
    }
    let record: Record =
        serde_json::from_slice(&fs::read(path).map_err(|error| error.to_string())?)
            .map_err(|error| format!("turn file attribution record is invalid: {error}"))?;
    if record.schema_version != 1 || record.changes.len() > MAX_CHANGES {
        return Err("turn file attribution record has an unsupported shape".into());
    }
    Ok(GetTurnFileAttributionResponse {
        available: true,
        scope: Some(record.scope),
        baseline_revision: Some(record.baseline_revision),
        final_revision: Some(record.final_revision),
        changes: record.changes,
        truncated: record.truncated,
    })
}

pub(crate) fn prune_except(
    state_root: &Path,
    retained_sessions: &[SessionId],
) -> Result<(), String> {
    let directory = state_root.join(DIRECTORY);
    if !directory.exists() {
        return Ok(());
    }
    let retained = retained_sessions
        .iter()
        .map(crate::event_journal::encoded_session_id)
        .collect::<BTreeSet<_>>();
    for entry in fs::read_dir(directory).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        if entry
            .file_type()
            .map_err(|error| error.to_string())?
            .is_dir()
            && !retained.contains(&entry.file_name().to_string_lossy().into_owned())
        {
            fs::remove_dir_all(entry.path()).map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

async fn capture_snapshot(workspace: &AgentPath) -> Option<GitSnapshot> {
    let status = crate::git::status(workspace.as_str().into()).await.ok()?;
    if !status.repository {
        return None;
    }
    let root = PathBuf::from(workspace.as_str());
    let changes = status.changes;
    let observations = tokio::task::spawn_blocking(move || observe_files(&root, &changes))
        .await
        .ok()?;
    Some(GitSnapshot {
        head: status.head,
        revision: status.revision,
        files: observations,
    })
}

fn observe_files(root: &Path, changes: &[GitFileChange]) -> HashMap<RelPath, FileState> {
    changes
        .iter()
        .map(|change| {
            let path = change.path.clone();
            let fingerprint = match fs::symlink_metadata(root.join(path.as_str())) {
                Ok(metadata) => {
                    let modified = metadata
                        .modified()
                        .ok()
                        .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
                        .map(|value| value.as_nanos())
                        .unwrap_or_default();
                    format!("{}:{modified}", metadata.len())
                }
                Err(_) => "missing".into(),
            };
            (
                path,
                FileState {
                    status: change.status.clone(),
                    fingerprint,
                },
            )
        })
        .collect()
}

fn compare(
    before: GitSnapshot,
    after: GitSnapshot,
    scope: TurnFileAttributionScope,
    committed_paths: Vec<RelPath>,
) -> Record {
    let paths = before
        .files
        .keys()
        .chain(after.files.keys())
        .cloned()
        .collect::<BTreeSet<_>>();
    let mut changed_paths = paths
        .iter()
        .filter(|path| {
            let before = before.files.get(*path);
            let after = after.files.get(*path);
            match (before, after) {
                (Some(before), Some(after)) => {
                    before.status != after.status || before.fingerprint != after.fingerprint
                }
                (None, None) => false,
                _ => true,
            }
        })
        .cloned()
        .collect::<Vec<_>>();
    for path in committed_paths {
        if !changed_paths.contains(&path) {
            changed_paths.push(path);
        }
    }
    changed_paths.sort_by(|left, right| left.as_str().cmp(right.as_str()));
    let truncated = changed_paths.len() > MAX_CHANGES;
    let changes = changed_paths
        .into_iter()
        .take(MAX_CHANGES)
        .map(|path| {
            let committed = before.head != after.head
                && !before.files.contains_key(&path)
                && !after.files.contains_key(&path);
            TurnFileChange {
                before_status: before.files.get(&path).map(|state| state.status.clone()),
                after_status: after
                    .files
                    .get(&path)
                    .map(|state| state.status.clone())
                    .or_else(|| committed.then(|| "committed".into())),
                path,
            }
        })
        .collect();
    Record {
        schema_version: 1,
        scope,
        baseline_revision: before.revision,
        final_revision: after.revision,
        changes,
        truncated,
    }
}

fn persist(
    state_root: &Path,
    session_id: &SessionId,
    turn_id: &TurnId,
    record: &Record,
) -> Result<(), String> {
    let records_root = state_root.join(DIRECTORY);
    let directory = records_root.join(crate::event_journal::encoded_session_id(session_id));
    fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for path in [&records_root, &directory] {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))
                .map_err(|error| error.to_string())?;
        }
    }
    let bytes = serde_json::to_vec(record).map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err("turn file attribution record exceeds 1 MiB".into());
    }
    let destination = record_path(state_root, session_id, turn_id);
    crate::atomic_file::write(&destination, &bytes).map_err(|error| error.to_string())
}

fn record_path(state_root: &Path, session_id: &SessionId, turn_id: &TurnId) -> PathBuf {
    state_root
        .join(DIRECTORY)
        .join(crate::event_journal::encoded_session_id(session_id))
        .join(format!("{}.json", encoded_turn_id(turn_id)))
}

fn encoded_turn_id(turn_id: &TurnId) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(turn_id.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comparison_reports_only_paths_that_changed_during_the_turn_window() {
        let path = RelPath::new("src/main.rs").unwrap();
        let unchanged = RelPath::new("README.md").unwrap();
        let before = GitSnapshot {
            head: Some("a".into()),
            revision: "before".into(),
            files: HashMap::from([
                (
                    path.clone(),
                    FileState {
                        status: " M".into(),
                        fingerprint: "1:1".into(),
                    },
                ),
                (
                    unchanged.clone(),
                    FileState {
                        status: " M".into(),
                        fingerprint: "2:2".into(),
                    },
                ),
            ]),
        };
        let after = GitSnapshot {
            head: Some("a".into()),
            revision: "after".into(),
            files: HashMap::from([
                (
                    path.clone(),
                    FileState {
                        status: "M ".into(),
                        fingerprint: "1:3".into(),
                    },
                ),
                (
                    unchanged,
                    FileState {
                        status: " M".into(),
                        fingerprint: "2:2".into(),
                    },
                ),
            ]),
        };
        let record = compare(
            before,
            after,
            TurnFileAttributionScope::ManagedWorktreeWindow,
            Vec::new(),
        );
        assert_eq!(record.changes.len(), 1);
        assert_eq!(record.changes[0].path, path);
        assert_eq!(record.changes[0].before_status.as_deref(), Some(" M"));
        assert_eq!(record.changes[0].after_status.as_deref(), Some("M "));
    }

    #[test]
    fn persisted_records_are_bounded_and_read_back_by_session_and_turn() {
        let directory = tempfile::tempdir().unwrap();
        let session_id = SessionId::parse("session-test").unwrap();
        let turn_id = TurnId::parse("turn-test").unwrap();
        let record = Record {
            schema_version: 1,
            scope: TurnFileAttributionScope::WorkspaceWindow,
            baseline_revision: "before".into(),
            final_revision: "after".into(),
            changes: vec![TurnFileChange {
                path: RelPath::new("src/lib.rs").unwrap(),
                before_status: None,
                after_status: Some(" M".into()),
            }],
            truncated: false,
        };
        persist(directory.path(), &session_id, &turn_id, &record).unwrap();
        let loaded = read(directory.path(), &session_id, &turn_id).unwrap();
        assert!(loaded.available);
        assert_eq!(
            loaded.scope,
            Some(TurnFileAttributionScope::WorkspaceWindow)
        );
        assert_eq!(loaded.changes, record.changes);
    }
}

#[cfg(test)]
#[test]
fn attribution_replacement_survives_process_kills() {
    crate::state_crash_tests::file(|root, generation| {
        let session = SessionId::parse("00000000-0000-4000-8000-000000000001").unwrap();
        let turn = TurnId::parse("turn-crash-fixture").unwrap();
        let record = Record {
            schema_version: 1,
            scope: TurnFileAttributionScope::WorkspaceWindow,
            baseline_revision: "baseline".into(),
            final_revision: generation.repeat(16 * 1024),
            changes: Vec::new(),
            truncated: false,
        };
        persist(root, &session, &turn, &record).unwrap();
        record_path(root, &session, &turn)
    });
}
