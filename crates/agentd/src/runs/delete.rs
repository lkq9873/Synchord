//! Explicit deletion of terminal collaboration runs and their owned resources.
use super::*;
use std::path::PathBuf;

const ACTIVE_REFUSAL: &str = "Stop the run before deleting it.";
const PREFLIGHT_SKIPPED_REASON: &str =
    "Not removed because a collaboration conversation is blocked from deletion.";
const SKIPPED_REASON: &str = "Not removed because an earlier cleanup step failed.";
const RECORD_RETAINED_REASON: &str = "Retained so deletion can be retried.";

pub(super) async fn delete(state: &Arc<ServerState>, params: Value) -> Answer {
    let params: RunParams = parse(params)?;
    let _gate = state.runs.mutations.lock().await;
    let record = get(state, &params.run_id)?;
    if record.run.status.is_active()
        || state
            .runs
            .workers
            .lock()
            .expect("run workers lock")
            .contains_key(&params.run_id)
    {
        return Err((-32002, ACTIVE_REFUSAL.into()));
    }

    let owned_sessions = owned_session_ids(&record.run, &record.evaluator_session_ids);
    let mut deleted_session_ids = Vec::new();
    let mut retained = Vec::new();
    let mut warnings = Vec::new();
    let mut record_mutated = false;

    // Preflight non-mutating session blockers so we do not tear down worktrees
    // or earlier conversations when a collaboration conversation cannot be deleted yet.
    {
        let opening = state
            .launching
            .lock()
            .await
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        let mut blockers = Vec::new();
        for session_id in &owned_sessions {
            if let Some(reason) = session_blocker(state, session_id, &opening).await {
                blockers.push(DeleteRunRemaining {
                    kind: DeleteRunRemainingKind::Session,
                    id: session_id.to_string(),
                    path: None,
                    reason,
                });
            }
        }
        if !blockers.is_empty() {
            return finish_incomplete(
                state,
                &params.run_id,
                &owned_sessions,
                deleted_session_ids,
                blockers,
                PREFLIGHT_SKIPPED_REASON,
                retained,
                warnings,
                record_mutated,
            )
            .await;
        }
    }

    // Close live collaboration-owned sessions before removing worktrees so no
    // Agent process keeps handles open inside a worktree or evaluator folder.
    for session_id in &owned_sessions {
        close_live_owned_session(state, session_id).await;
    }

    // Remove worktrees in deterministic order, persisting each removal so any
    // failure stops in a truthful, retryable state.
    let mut worktrees: Vec<_> = record.worktrees.into_iter().collect();
    worktrees.sort_by(|left, right| left.0.cmp(&right.0));
    for (member_id, worktree) in worktrees {
        if let Err(error) = isolation::remove(&worktree).await {
            return finish_incomplete(
                state,
                &params.run_id,
                &owned_sessions,
                deleted_session_ids,
                vec![DeleteRunRemaining {
                    kind: DeleteRunRemainingKind::Worktree,
                    id: member_id,
                    path: Some(worktree.path),
                    reason: error,
                }],
                SKIPPED_REASON,
                retained,
                warnings,
                record_mutated,
            )
            .await;
        }
        if let Err(error) = state.runs.update(&params.run_id, |r| {
            r.worktrees.remove(&member_id);
        }) {
            return finish_incomplete(
                state,
                &params.run_id,
                &owned_sessions,
                deleted_session_ids,
                vec![DeleteRunRemaining {
                    kind: DeleteRunRemainingKind::RunRecord,
                    id: params.run_id.to_string(),
                    path: Some(
                        record::file(&state.runs.root, &params.run_id)
                            .to_string_lossy()
                            .into_owned(),
                    ),
                    reason: format!("Could not save the run: {error}"),
                }],
                SKIPPED_REASON,
                retained,
                warnings,
                record_mutated,
            )
            .await;
        }
        record_mutated = true;
    }

    if let Some(dir) = worktrees_dir(&state.runs.root, &params.run_id) {
        let _ = std::fs::remove_dir(dir);
    }

    // Forget the pinned Git base ref once all worktrees are gone.
    if let Some(base) = record.base {
        if Path::new(&base.repository).join(".git").exists()
            && let Err(error) = isolation::forget_run_base(&base, params.run_id.as_str()).await
        {
            return finish_incomplete(
                state,
                &params.run_id,
                &owned_sessions,
                deleted_session_ids,
                vec![DeleteRunRemaining {
                    kind: DeleteRunRemainingKind::RunBase,
                    id: run_base_ref(&params.run_id),
                    path: Some(base.repository),
                    reason: error,
                }],
                SKIPPED_REASON,
                retained,
                warnings,
                record_mutated,
            )
            .await;
        }
        if let Err(error) = state.runs.update(&params.run_id, |r| {
            r.base = None;
            r.run.status = RunStatus::Discarded;
        }) {
            return finish_incomplete(
                state,
                &params.run_id,
                &owned_sessions,
                deleted_session_ids,
                vec![DeleteRunRemaining {
                    kind: DeleteRunRemainingKind::RunRecord,
                    id: params.run_id.to_string(),
                    path: Some(
                        record::file(&state.runs.root, &params.run_id)
                            .to_string_lossy()
                            .into_owned(),
                    ),
                    reason: format!("Could not save the run: {error}"),
                }],
                SKIPPED_REASON,
                retained,
                warnings,
                record_mutated,
            )
            .await;
        }
        record_mutated = true;
    } else if record_mutated
        && record.run.status != RunStatus::Discarded
        && let Err(error) = state.runs.update(&params.run_id, |r| {
            r.run.status = RunStatus::Discarded;
        })
    {
        return finish_incomplete(
            state,
            &params.run_id,
            &owned_sessions,
            deleted_session_ids,
            vec![DeleteRunRemaining {
                kind: DeleteRunRemainingKind::RunRecord,
                id: params.run_id.to_string(),
                path: Some(
                    record::file(&state.runs.root, &params.run_id)
                        .to_string_lossy()
                        .into_owned(),
                ),
                reason: format!("Could not save the run: {error}"),
            }],
            SKIPPED_REASON,
            retained,
            warnings,
            record_mutated,
        )
        .await;
    }

    // Delete every collaboration-owned Synchord conversation (never origin_session_id)
    // and clear read-only registrations only after the corresponding saved session is gone.
    for session_id in &owned_sessions {
        let failure = delete_owned_session(
            state,
            session_id,
            &mut deleted_session_ids,
            &mut retained,
            &mut warnings,
        )
        .await;
        if let Some(item) = failure {
            return finish_incomplete(
                state,
                &params.run_id,
                &owned_sessions,
                deleted_session_ids,
                vec![item],
                SKIPPED_REASON,
                retained,
                warnings,
                record_mutated,
            )
            .await;
        }
    }

    // Remove the run's scratch evaluator folder (never shared `muse-data`).
    if let Some(eval_dir) = evaluator_dir(&state.runs.root, &params.run_id)
        && let Err(reason) = remove_evaluator_dir(&state.runs.root, &eval_dir)
    {
        return finish_incomplete(
            state,
            &params.run_id,
            &owned_sessions,
            deleted_session_ids,
            vec![DeleteRunRemaining {
                kind: DeleteRunRemainingKind::EvaluatorDirectory,
                id: params.run_id.to_string(),
                path: Some(eval_dir.to_string_lossy().into_owned()),
                reason,
            }],
            SKIPPED_REASON,
            retained,
            warnings,
            record_mutated,
        )
        .await;
    }

    // Every owned resource is gone; now remove the persisted record file and
    // in-memory copy together.
    match state.runs.remove(&params.run_id) {
        Ok(Some(removed)) => {
            events::notify_deleted(state, &removed.run_id, removed.version.saturating_add(1)).await;
            Ok(json!(DeleteRunResponse {
                run_id: params.run_id,
                deleted: true,
                deleted_session_ids,
                remaining: Vec::new(),
                retained,
                warnings,
                run: None,
            }))
        }
        Ok(None) => Err((-32001, "run not found".into())),
        Err(error) => {
            finish_incomplete(
                state,
                &params.run_id,
                &owned_sessions,
                deleted_session_ids,
                vec![DeleteRunRemaining {
                    kind: DeleteRunRemainingKind::RunRecord,
                    id: params.run_id.to_string(),
                    path: Some(
                        record::file(&state.runs.root, &params.run_id)
                            .to_string_lossy()
                            .into_owned(),
                    ),
                    reason: error.to_string(),
                }],
                SKIPPED_REASON,
                retained,
                warnings,
                record_mutated,
            )
            .await
        }
    }
}

/// Every conversation created by the run itself, deduplicated in deterministic
/// order. Never includes `origin_session_id`.
fn owned_session_ids(run: &CollaborationRun, evaluators: &[SessionId]) -> Vec<SessionId> {
    let origin = run.origin_session_id.as_ref();
    let mut ids = Vec::new();
    let mut push = |candidate: Option<&SessionId>| {
        if let Some(id) = candidate
            && origin != Some(id)
            && !ids.contains(id)
        {
            ids.push(id.clone());
        }
    };
    for member in &run.members {
        push(member.session_id.as_ref());
    }
    push(run.judge_session_id.as_ref());
    if let Some(gathering) = &run.gathering {
        push(gathering.gatherer_session_id.as_ref());
    }
    if let Some(review_loop) = &run.review_loop {
        for round in &review_loop.rounds {
            push(round.reviewer_session_id.as_ref());
        }
    }
    for evaluator in evaluators {
        push(Some(evaluator));
    }
    if let Some(discussion) = &run.discussion {
        for turn in &discussion.turns {
            push(turn.session_id.as_ref());
        }
    }
    ids
}

fn run_base_ref(id: &RunId) -> String {
    format!("refs/synchord/runs/{}", id.as_str())
}

fn safe_run_segment(id: &RunId) -> Option<&str> {
    let raw = id.as_str();
    (!raw.is_empty() && raw.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')).then_some(raw)
}

fn worktrees_dir(root: &Path, id: &RunId) -> Option<PathBuf> {
    Some(root.join("run-worktrees").join(safe_run_segment(id)?))
}

fn evaluator_dir(root: &Path, id: &RunId) -> Option<PathBuf> {
    let segment = safe_run_segment(id)?;
    (segment != "muse-data").then(|| root.join("run-evaluators").join(segment))
}

fn remove_evaluator_dir(root: &Path, eval_dir: &Path) -> Result<(), String> {
    let parent = root.join("run-evaluators");
    if std::fs::symlink_metadata(&parent).is_ok_and(|meta| crate::path_guard::is_redirect(&meta)) {
        return Err(
            "Evaluator directory parent is a symbolic link or redirect and was not removed.".into(),
        );
    }
    let meta = match std::fs::symlink_metadata(eval_dir) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    if crate::path_guard::is_redirect(&meta) || !meta.is_dir() {
        return Err(
            "Evaluator directory is a symbolic link or redirect and was not removed.".into(),
        );
    }
    std::fs::remove_dir_all(eval_dir).map_err(|error| error.to_string())
}

async fn session_blocker(
    state: &ServerState,
    session_id: &SessionId,
    opening: &[SessionId],
) -> Option<String> {
    if let Some(reason) = crate::relocation::refusal(&state.runs.root, session_id) {
        return Some(reason);
    }
    if opening.contains(session_id) {
        return Some(crate::OPENING_REFUSAL.to_owned());
    }
    state
        .durable_store
        .lock()
        .await
        .attached_refusal(session_id)
}

async fn close_live_owned_session(state: &ServerState, session_id: &SessionId) {
    let _lifecycle = state.session_lifecycle.lock().await;
    close_live_owned_session_locked(state, session_id).await;
}

/// Caller holds `state.session_lifecycle`.
async fn close_live_owned_session_locked(state: &ServerState, session_id: &SessionId) {
    crate::conversation_titles::stop(session_id);
    if let Some(session) = state.sessions.lock().await.remove(session_id) {
        state
            .idle_since
            .lock()
            .expect("idle lock poisoned")
            .remove(session_id);
        session.close_and_wait().await;
    }
    crate::close_session_terminals(state, session_id).await;
}

async fn delete_owned_session(
    state: &Arc<ServerState>,
    session_id: &SessionId,
    deleted_session_ids: &mut Vec<SessionId>,
    retained: &mut Vec<String>,
    warnings: &mut Vec<String>,
) -> Option<DeleteRunRemaining> {
    let _lifecycle = state.session_lifecycle.lock().await;
    let opening = state
        .launching
        .lock()
        .await
        .keys()
        .cloned()
        .collect::<Vec<_>>();
    if let Some(reason) = session_blocker(state, session_id, &opening).await {
        return Some(DeleteRunRemaining {
            kind: DeleteRunRemainingKind::Session,
            id: session_id.to_string(),
            path: None,
            reason,
        });
    }
    if state.teams.record_exists(session_id) {
        crate::team::forget_lead(state, session_id).await;
    }
    close_live_owned_session_locked(state, session_id).await;
    crate::team::forget_head(state, session_id).await;

    match crate::session_deletion::delete_saved(state, session_id, &opening).await {
        Ok(outcome) => {
            if outcome.deleted {
                deleted_session_ids.push(session_id.clone());
                for item in outcome.retained {
                    if !retained.contains(&item) {
                        retained.push(item);
                    }
                }
                warnings.extend(outcome.warnings);
            }
        }
        Err(error) => {
            return Some(DeleteRunRemaining {
                kind: DeleteRunRemainingKind::Session,
                id: session_id.to_string(),
                path: None,
                reason: error.to_string(),
            });
        }
    }

    if let Err(error) = readonly::clear(&state.runs.root, session_id) {
        return Some(DeleteRunRemaining {
            kind: DeleteRunRemainingKind::ReadOnlyMarker,
            id: session_id.to_string(),
            path: Some(
                readonly::marker(&state.runs.root, session_id)
                    .to_string_lossy()
                    .into_owned(),
            ),
            reason: error.to_string(),
        });
    }
    None
}

#[allow(clippy::too_many_arguments)]
async fn finish_incomplete(
    state: &ServerState,
    run_id: &RunId,
    owned_sessions: &[SessionId],
    deleted_session_ids: Vec<SessionId>,
    mut remaining: Vec<DeleteRunRemaining>,
    skipped_reason: &str,
    retained: Vec<String>,
    warnings: Vec<String>,
    record_mutated: bool,
) -> Answer {
    let already_listed = |items: &[DeleteRunRemaining], kind: DeleteRunRemainingKind, id: &str| {
        items.iter().any(|item| item.kind == kind && item.id == id)
    };
    let current = state.runs.get(run_id);
    if let Some(current) = &current {
        let mut worktrees: Vec<_> = current.worktrees.iter().collect();
        worktrees.sort_by(|left, right| left.0.cmp(right.0));
        for (member_id, worktree) in worktrees {
            if !already_listed(&remaining, DeleteRunRemainingKind::Worktree, member_id) {
                remaining.push(DeleteRunRemaining {
                    kind: DeleteRunRemainingKind::Worktree,
                    id: member_id.clone(),
                    path: Some(worktree.path.clone()),
                    reason: skipped_reason.into(),
                });
            }
        }
        if let Some(base) = &current.base {
            let ref_name = run_base_ref(run_id);
            if !already_listed(&remaining, DeleteRunRemainingKind::RunBase, &ref_name) {
                remaining.push(DeleteRunRemaining {
                    kind: DeleteRunRemainingKind::RunBase,
                    id: ref_name,
                    path: Some(base.repository.clone()),
                    reason: skipped_reason.into(),
                });
            }
        }
    }

    let store = state.durable_store.lock().await;
    let live = state.sessions.lock().await;
    let launching = state.launching.lock().await;
    for session_id in owned_sessions {
        let sid = session_id.to_string();
        let session_present = store.contains_session(session_id)
            || live.contains_key(session_id)
            || launching.contains_key(session_id);
        let marker_present = readonly::contains(&state.runs.root, session_id);
        if session_present && !already_listed(&remaining, DeleteRunRemainingKind::Session, &sid) {
            remaining.push(DeleteRunRemaining {
                kind: DeleteRunRemainingKind::Session,
                id: sid.clone(),
                path: None,
                reason: skipped_reason.into(),
            });
        }
        if marker_present
            && !session_present
            && !already_listed(&remaining, DeleteRunRemainingKind::ReadOnlyMarker, &sid)
        {
            remaining.push(DeleteRunRemaining {
                kind: DeleteRunRemainingKind::ReadOnlyMarker,
                id: sid,
                path: Some(
                    readonly::marker(&state.runs.root, session_id)
                        .to_string_lossy()
                        .into_owned(),
                ),
                reason: skipped_reason.into(),
            });
        }
    }
    drop(launching);
    drop(live);
    drop(store);

    if let Some(eval_dir) = evaluator_dir(&state.runs.root, run_id)
        && std::fs::symlink_metadata(&eval_dir).is_ok()
        && !already_listed(
            &remaining,
            DeleteRunRemainingKind::EvaluatorDirectory,
            run_id.as_str(),
        )
    {
        remaining.push(DeleteRunRemaining {
            kind: DeleteRunRemainingKind::EvaluatorDirectory,
            id: run_id.to_string(),
            path: Some(eval_dir.to_string_lossy().into_owned()),
            reason: skipped_reason.into(),
        });
    }

    if !already_listed(
        &remaining,
        DeleteRunRemainingKind::RunRecord,
        run_id.as_str(),
    ) {
        remaining.push(DeleteRunRemaining {
            kind: DeleteRunRemainingKind::RunRecord,
            id: run_id.to_string(),
            path: Some(
                record::file(&state.runs.root, run_id)
                    .to_string_lossy()
                    .into_owned(),
            ),
            reason: RECORD_RETAINED_REASON.into(),
        });
    }

    let run = current.map(|record| record.run);
    if record_mutated && let Some(run) = &run {
        notify(state, run).await;
    }

    Ok(json!(DeleteRunResponse {
        run_id: run_id.clone(),
        deleted: false,
        deleted_session_ids,
        remaining,
        retained,
        warnings,
        run,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent() -> RunAgent {
        RunAgent {
            agent: AgentKind::Codex,
            model: "fixture".into(),
            reasoning_effort: None,
            permission_mode: None,
        }
    }

    fn member(id: &str, session_id: Option<SessionId>) -> RunMember {
        RunMember {
            member_id: id.into(),
            selection: agent(),
            status: RunMemberStatus::Completed,
            session_id,
            turn_id: None,
            worktree_path: None,
            setup: None,
            check: None,
            changes: RunChanges::default(),
            last_message: None,
            detail: None,
        }
    }

    #[test]
    fn owned_session_ids_collects_every_run_session_deduped_and_never_origin() {
        let origin = SessionId::parse("origin").unwrap();
        let m1 = SessionId::parse("member-1").unwrap();
        let m2 = SessionId::parse("member-2").unwrap();
        let judge = SessionId::parse("judge-1").unwrap();
        let gatherer = SessionId::parse("gatherer-1").unwrap();
        let rev1 = SessionId::parse("reviewer-1").unwrap();
        let rev2 = SessionId::parse("judge-1").unwrap(); // duplicate of judge
        let disc_extra = SessionId::parse("discussion-extra").unwrap();

        let run = CollaborationRun {
            run_id: RunId::parse("run-1").unwrap(),
            origin_session_id: Some(origin.clone()),
            workspace_path: crate::test_paths::agent_path("tmp"),
            task: "task".into(),
            review_loop: Some(RunReviewLoop {
                reviewer: agent(),
                max_rounds: 2,
                rounds: vec![
                    RunReviewRound {
                        round: 1,
                        status: RunReviewRoundStatus::Reviewed,
                        implementation_turn_id: None,
                        reviewer_session_id: Some(rev1.clone()),
                        review_turn_id: None,
                        check: None,
                        changes: RunChanges::default(),
                        decision: None,
                        raw_text: None,
                        detail: None,
                    },
                    RunReviewRound {
                        round: 2,
                        status: RunReviewRoundStatus::Reviewed,
                        implementation_turn_id: None,
                        reviewer_session_id: Some(rev2),
                        review_turn_id: None,
                        check: None,
                        changes: RunChanges::default(),
                        decision: None,
                        raw_text: None,
                        detail: None,
                    },
                ],
                outcome: Some(RunReviewLoopOutcome::NoBlockingFindings),
            }),
            discussion: Some(RunDiscussion {
                active_request_id: None,
                turns: vec![
                    RunDiscussionTurn {
                        number: 1,
                        request_id: "r1".into(),
                        member_id: "m1".into(),
                        session_id: Some(m1.clone()),
                        turn_id: None,
                        status: RunMemberStatus::Completed,
                        sent_after_turn: 0,
                        sent_through_turn: 0,
                        task_included: true,
                        delivered: true,
                        message: None,
                        reply: None,
                        reply_truncated: false,
                        detail: None,
                    },
                    RunDiscussionTurn {
                        number: 2,
                        request_id: "r2".into(),
                        member_id: "m2".into(),
                        session_id: Some(disc_extra.clone()),
                        turn_id: None,
                        status: RunMemberStatus::Completed,
                        sent_after_turn: 0,
                        sent_through_turn: 1,
                        task_included: true,
                        delivered: true,
                        message: None,
                        reply: None,
                        reply_truncated: false,
                        detail: None,
                    },
                ],
            }),
            status: RunStatus::Completed,
            members: vec![
                member("m1", Some(m1.clone())),
                member("m2", Some(m2.clone())),
                // Defensive check: even if a record somehow pointed a slot at
                // origin_session_id, it must never be treated as owned.
                member("m3", Some(origin.clone())),
            ],
            check_command: None,
            judge: Some(agent()),
            judge_session_id: Some(judge.clone()),
            judge_turn_id: None,
            verdict: None,
            adoption: None,
            gathering: Some(RunGathering {
                gatherer: agent(),
                gatherer_session_id: Some(gatherer.clone()),
                gatherer_turn_id: None,
                summary: None,
                proposed_merge: None,
                raw_text: None,
                detail: None,
                gathered_at_unix_ms: Some(1),
            }),
            detail: None,
            version: 1,
            created_at_unix_ms: 0,
            updated_at_unix_ms: 0,
        };

        let earlier_judge = SessionId::parse("judge-0").unwrap();
        let earlier_gatherer = SessionId::parse("gatherer-0").unwrap();
        let owned = owned_session_ids(
            &run,
            &[
                earlier_judge.clone(),
                judge.clone(),
                earlier_gatherer.clone(),
                origin.clone(),
            ],
        );
        assert_eq!(
            owned,
            vec![
                m1,
                m2,
                judge,
                gatherer,
                rev1,
                earlier_judge,
                earlier_gatherer,
                disc_extra
            ]
        );
        assert!(!owned.contains(&origin));
    }

    #[test]
    fn evaluator_dir_rejects_shared_muse_data_and_traversal() {
        let root = Path::new("/tmp/state");
        assert!(evaluator_dir(root, &RunId::parse("muse-data").unwrap()).is_none());
        assert!(evaluator_dir(root, &RunId::parse("../escape").unwrap()).is_none());
        assert_eq!(
            evaluator_dir(root, &RunId::parse("0000-abcd").unwrap()),
            Some(root.join("run-evaluators").join("0000-abcd"))
        );
    }
}
