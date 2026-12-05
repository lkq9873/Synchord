//! Claude Code's file checkpoints use paths relative to the process cwd.
//! Record the turns in a folder before leaving it. Turns that follow an
//! observed change keep the current folder until the next binding is saved.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;

use synchord_protocol::{AgentPath, SessionId, SessionSnapshot, TurnId};

use super::Binding;
use crate::native_history::claude;

// A null value keeps a turn in the map even when an older binding left its
// folder unknown. A later change must not assign that turn to a newer folder.
pub(super) type TurnWorkspaces = BTreeMap<String, Option<AgentPath>>;

fn read(root: &Path, id: &SessionId) -> io::Result<Option<Binding>> {
    super::binding(root, id).map_err(io::Error::other)
}

fn binding_matches_workspace(binding: &Binding, workspace: &AgentPath) -> bool {
    *workspace == binding.source || *workspace == binding.target
}

pub(super) fn before_change(
    root: &Path,
    session: &SessionId,
    snapshot: &SessionSnapshot,
) -> TurnWorkspaces {
    let was_moved = crate::relocation::was_moved(root, session);
    let (mut workspaces, known) = match read(root, session) {
        Ok(None) => (TurnWorkspaces::new(), !was_moved),
        Ok(Some(binding)) => {
            let known = !was_moved
                && binding.claude_turn_workspaces.is_some()
                && binding_matches_workspace(&binding, &snapshot.workspace_path);
            (binding.claude_turn_workspaces.unwrap_or_default(), known)
        }
        Err(_) => (TurnWorkspaces::new(), false),
    };
    let mut recorded = TurnWorkspaces::new();
    for turn in &snapshot.turns {
        let id = turn.turn_id.as_str();
        let workspace = workspaces
            .remove(id)
            .unwrap_or_else(|| known.then(|| snapshot.workspace_path.clone()));
        recorded.insert(id.to_owned(), workspace);
    }
    if *session == snapshot.session_id {
        // Keep older records for the same conversation. A fork inherits only
        // the turns in its saved prefix.
        recorded.append(&mut workspaces);
    }
    recorded
}

pub(crate) fn checkpoint_workspace(
    root: &Path,
    session: &SessionId,
    native_id: &str,
    turn: &TurnId,
    current: &AgentPath,
    known_turn: bool,
) -> Option<AgentPath> {
    // A Git workspace move has its own binding and may have happened between
    // directory changes. The native transcript identifies any unrecorded turns.
    let was_moved = crate::relocation::was_moved(root, session);
    match read(root, session) {
        Ok(None) if !was_moved => return Some(current.clone()),
        Ok(Some(binding)) => {
            if let Some(workspaces) = &binding.claude_turn_workspaces {
                match workspaces.get(turn.as_str()) {
                    Some(Some(workspace)) => return Some(workspace.clone()),
                    None if known_turn
                        && !was_moved
                        && binding_matches_workspace(&binding, current) =>
                    {
                        return Some(current.clone());
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
    // Older directory bindings only kept the latest source and target.
    // Claude Code's own message entry can still identify the exact folder.
    let transcript = claude::transcript_path(native_id).or_else(|| {
        if !known_turn {
            return None;
        }
        let fork = crate::pending_fork::read(root, session)?;
        claude::transcript_path(&fork.source_native_session_id)
    })?;
    claude::checkpoint_workspace(&transcript, turn)
}
