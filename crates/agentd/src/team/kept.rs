//! A member's kept worktree, merged back on request. A member stopped, failed
//! or interrupted keeps its own worktree unmerged, and a completed one
//! whose merge failed keeps it too; the user can bring its changes into the
//! leader's checkout later, as a completed brief's come back, instead of
//! losing them with its conversation.
use std::path::Path;
use std::sync::Arc;

use synchord_protocol::{
    RpcClient, SessionId, SessionReleasedNotification, TeamHeadMerge, TurnStatus,
};

use super::heads::notify;
use super::isolation;
use crate::ServerState;

const KEPT: &str = "Its changes were not merged";
const UNMERGED: &str = "Its changes could not be merged back";

/// What a head's detail says when its worktree is kept unmerged.
pub(super) fn kept_note(path: &str) -> String {
    format!("{KEPT}; they stay in its worktree at {path}.")
}

/// What a head's detail says when merging its worktree back failed.
pub(super) fn unmerged_note(error: &str, path: &str) -> String {
    format!("{UNMERGED} ({error}); they stay in its worktree at {path}.")
}

/// What a head's detail says when some paths had nowhere to go in the checkout.
pub(super) fn unmerged_paths_note(unmerged: &[String], path: &str) -> Option<String> {
    (!unmerged.is_empty()).then(|| {
        unmerged_note(
            &format!(
                "not written to your checkout: {}",
                super::heads::listed(unmerged)
            ),
            path,
        )
    })
}

/// A head's detail without the sentence saying where its changes stayed,
/// once they came back; nothing when that was all it said.
fn without_kept_note(detail: &str) -> Option<String> {
    let cut = [KEPT, UNMERGED]
        .iter()
        .filter_map(|note| detail.find(note))
        .min()
        .unwrap_or(detail.len());
    let rest = detail[..cut].trim_end();
    (!rest.is_empty()).then(|| rest.to_owned())
}

/// Why a merge on request was refused, as the RPC answers it.
type Refusal = (i32, String);

fn refused<T>(message: &str) -> Result<T, Refusal> {
    Err((-32002, message.to_owned()))
}

/// Merge `head`'s kept worktree into its leader's checkout, three-way and
/// file by file as a completed brief's is, then remove the worktree. An idle
/// Agent process of the head, and its terminals, close first -- nothing may
/// write in the worktree while it is read -- and the head does not start
/// again meanwhile. Afterwards its conversation reads as a merged head's:
/// readable, not continued.
pub(crate) async fn merge(
    state: &Arc<ServerState>,
    client: &RpcClient,
    lead: &SessionId,
    head: &SessionId,
) -> Result<TeamHeadMerge, Refusal> {
    // One merge of a head at a time, from the first look to the last write:
    // a second request finds it merged, not half merged.
    let Some(hold) = state.teams.hold_for_merge(head) else {
        return refused("This member's worktree is already being merged back.");
    };
    let entry = state
        .teams
        .record(lead)
        .ok_or_else(|| (-32602, "That conversation leads no team.".to_owned()))?
        .heads
        .into_iter()
        .find(|entry| &entry.session_id == head)
        .ok_or_else(|| {
            (
                -32602,
                "That conversation is not a member of this team.".to_owned(),
            )
        })?;
    if entry.status.is_active() {
        return refused(
            "This member is still working; its worktree is merged back when it finishes.",
        );
    }
    if entry.merged.is_some() && entry.worktree.is_none() {
        return refused("This member's worktree was already merged back.");
    }
    let Some(worktree) = entry.worktree.clone() else {
        return refused("This member has no worktree of its own to merge back.");
    };
    if !Path::new(&worktree.path).is_dir() {
        return Err((
            -32002,
            format!(
                "Its worktree at {} is gone, so there is nothing to merge back.",
                worktree.path
            ),
        ));
    }
    // A finished brief's merge waits for another conversation's turn in the
    // leader's checkout; the user can ask again once it ends.
    let workspace = state
        .durable_store
        .lock()
        .await
        .session(lead)
        .map(|stored| stored.workspace_path.clone());
    if let Some(workspace) = &workspace
        && crate::workspace_peer_refusal(state, lead, workspace)
            .await
            .is_some()
    {
        return refused(
            "Another conversation is working in the leader's checkout; merge this member back once its turn ends.",
        );
    }
    let released = {
        let _lifecycle = state.session_lifecycle.lock().await;
        if state.launching.lock().await.contains_key(head) {
            return refused(
                "This member's conversation is starting; merge it back once it is idle.",
            );
        }
        let live = state.sessions.lock().await.get(head).cloned();
        if let Some(session) = &live {
            let running = session
                .snapshot()
                .await
                .turns
                .iter()
                .any(|turn| turn.status == TurnStatus::Running);
            let queued = state
                .durable_store
                .lock()
                .await
                .session(head)
                .is_some_and(|stored| stored.has_queued_prompts());
            if running || queued {
                return refused(
                    "This member's conversation is working in its worktree; merge it back once its turn ends.",
                );
            }
        }
        if let Some(session) = &live {
            state.sessions.lock().await.remove(head);
            state
                .idle_since
                .lock()
                .expect("idle lock poisoned")
                .remove(head);
            session.close_and_wait().await;
        }
        // Its terminals run in the worktree, which is about to go.
        crate::close_session_terminals(state, head).await;
        live.is_some()
    };
    if released {
        let released = SessionReleasedNotification {
            session_id: head.clone(),
        };
        if let Ok(params) = serde_json::to_value(released) {
            let _ = client.notify("session.released", params).await;
        }
    }
    let merged = match isolation::merge_back(&worktree, &entry.handle).await {
        Ok(merged) => merged,
        Err(error) => {
            drop(hold);
            notify(state, client, lead).await;
            return Err((-32002, unmerged_note(&error, &worktree.path)));
        }
    };
    let keep_worktree = merged.keeps_worktree();
    let note = unmerged_paths_note(&merged.unmerged, &worktree.path);
    if let Err(error) = state.teams.update_head(head, |entry| {
        entry.merged = Some(merged.clone());
        let base_detail = entry
            .detail
            .take()
            .and_then(|detail| without_kept_note(&detail));
        entry.detail = match (base_detail, note) {
            (Some(detail), Some(note)) => Some(format!("{detail} {note}")),
            (Some(detail), None) => Some(detail),
            (None, Some(note)) => Some(note),
            (None, None) => None,
        };
    }) {
        eprintln!("agentd: could not record a member's merge: {error}");
    }
    if !keep_worktree {
        match isolation::remove(&worktree).await {
            Ok(()) => {
                let _ = state.teams.update_head(head, |entry| entry.worktree = None);
            }
            Err(error) => eprintln!("agentd: could not remove a merged member's worktree: {error}"),
        }
    }
    drop(hold);
    notify(state, client, lead).await;
    Ok(merged)
}

/// Why `session`'s Agent cannot start now: it is a head whose kept worktree
/// is being merged back.
pub(crate) fn launch_refusal(state: &ServerState, session: &SessionId) -> Option<String> {
    state.teams.merging(session).then(|| {
        "Synchord is merging this member's worktree back into its leader's checkout; open it again once that is done.".to_owned()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Once a kept worktree came back, the head's detail stops saying where
    /// its changes stay, and keeps what it said before.
    #[test]
    fn a_merged_heads_detail_drops_the_kept_note() {
        let path = "/state/team-worktrees/1";
        assert_eq!(
            without_kept_note(&format!("Stopped by the leader. {}", kept_note(path))).as_deref(),
            Some("Stopped by the leader.")
        );
        assert_eq!(without_kept_note(&kept_note(path)), None);
        assert_eq!(
            without_kept_note(&format!(
                "The Synchord service stopped while this member was working. {}",
                unmerged_note("Git failed", path)
            ))
            .as_deref(),
            Some("The Synchord service stopped while this member was working.")
        );
        assert_eq!(
            without_kept_note("Its Agent process exited.").as_deref(),
            Some("Its Agent process exited.")
        );
        let unmerged = unmerged_paths_note(&["vendor/tool".into()], path).unwrap();
        assert_eq!(
            unmerged,
            "Its changes could not be merged back (not written to your checkout: vendor/tool); they stay in its worktree at /state/team-worktrees/1."
        );
        assert_eq!(without_kept_note(&unmerged), None);
    }
}
