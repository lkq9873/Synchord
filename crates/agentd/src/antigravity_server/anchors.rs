//! Durable turn-to-step boundaries, owned by this transport and native ID.
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use synchord_protocol::{SessionId, TurnId};

pub(crate) const DIRECTORY: &str = "antigravity-turns";

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Anchor {
    pub(super) turn_id: TurnId,
    pub(super) step_index: u32,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Anchors {
    schema_version: u32,
    cascade_id: String,
    pub(super) turns: Vec<Anchor>,
    #[serde(default)]
    pub(super) grants: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) side_start: Option<u32>,
}

impl Anchors {
    pub(super) fn fork(&self, cascade: &str, last: u32) -> Self {
        let mut fork = Self::new(cascade);
        fork.turns = self
            .turns
            .iter()
            .filter(|a| a.step_index <= last)
            .cloned()
            .collect();
        fork
    }
    pub(super) fn new(cascade: &str) -> Self {
        Self {
            schema_version: 1,
            cascade_id: cascade.into(),
            turns: Vec::new(),
            grants: Vec::new(),
            side_start: None,
        }
    }
    pub(super) fn new_side(cascade: &str, side_start: u32) -> Self {
        Self {
            side_start: Some(side_start),
            ..Self::new(cascade)
        }
    }
    pub(super) fn turn_for_step(&self, step_index: u32) -> Option<TurnId> {
        self.turns
            .iter()
            .filter(|a| a.step_index <= step_index)
            .max_by_key(|a| a.step_index)
            .map(|a| a.turn_id.clone())
    }
    pub(super) fn load(root: &Path, session: &SessionId, cascade: &str) -> Result<Self, String> {
        let path = file(root, session);
        match std::fs::metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self {
                schema_version: 1,
                cascade_id: cascade.into(),
                turns: Vec::new(),
                grants: Vec::new(),
                side_start: None,
            }),
            Ok(meta) if meta.len() <= 1024 * 1024 => {
                let record: Self = serde_json::from_slice(
                    &std::fs::read(path).map_err(|_| "Cannot read Antigravity turn boundaries")?,
                )
                .map_err(|_| "Invalid Antigravity turn boundaries")?;
                if record.schema_version != 1
                    || record.cascade_id != cascade
                    || record.turns.len() > 4096
                    || record.grants.len() > 1024
                    || record
                        .grants
                        .iter()
                        .any(|s| s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
                {
                    return Err("Antigravity turn boundaries do not match this conversation".into());
                }
                Ok(record)
            }
            _ => Err("Cannot inspect Antigravity turn boundaries".into()),
        }
    }

    pub(super) fn save(&self, root: &Path, session: &SessionId) -> Result<(), String> {
        if self.turns.len() > 4096 {
            return Err("Antigravity turn boundary capacity reached".into());
        }
        let path = file(root, session);
        std::fs::create_dir_all(path.parent().unwrap())
            .map_err(|_| "Cannot create Antigravity turn boundary directory")?;
        let bytes =
            serde_json::to_vec(self).map_err(|_| "Cannot encode Antigravity turn boundaries")?;
        crate::persistence::write_atomically(
            path.parent().unwrap(),
            path.file_name().unwrap().to_str().unwrap(),
            &bytes,
        )
        .map_err(|_| "Cannot save Antigravity turn boundaries".into())
    }
}

impl crate::session::ForkState for Anchors {
    fn save(&self, root: &Path, session: &SessionId) -> Result<(), String> {
        Self::save(self, root, session)
    }
    fn remove(&self, root: &Path, session: &SessionId) {
        remove(root, session);
    }
}

pub(crate) fn remove(root: &Path, session: &SessionId) {
    let _ = std::fs::remove_file(file(root, session));
}

pub(crate) fn prune_except(root: &Path, retained: &[SessionId]) -> std::io::Result<()> {
    let directory = root.join(DIRECTORY);
    if !directory.exists() {
        return Ok(());
    }
    let keep = retained
        .iter()
        .map(|id| file(root, id))
        .collect::<std::collections::HashSet<_>>();
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_type()?.is_file()
            && entry.path().extension().is_some_and(|e| e == "json")
            && !keep.contains(&entry.path())
        {
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

fn file(root: &Path, session: &SessionId) -> PathBuf {
    root.join(DIRECTORY).join(format!(
        "{}.json",
        crate::event_journal::encoded_session_id(session)
    ))
}
