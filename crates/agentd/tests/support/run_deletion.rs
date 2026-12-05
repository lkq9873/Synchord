use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use std::collections::HashSet;

impl Harness {
    async fn create_origin_session(&self) -> String {
        self.rpc(
            "session.create",
            json!({
                "workspacePath": self.workspace(),
                "agent": "codex",
                "model": "fixture",
                "transport": "native"
            }),
        )
        .await["snapshot"]["sessionId"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    async fn session_ids(&self) -> HashSet<String> {
        self.rpc("session.list", json!({})).await["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["sessionId"].as_str().unwrap().to_owned())
            .collect()
    }

    fn run_file(&self, id: &Value) -> PathBuf {
        self.root
            .path()
            .join("state/runs")
            .join(format!("{}.json", id.as_str().unwrap()))
    }

    fn reader_marker(&self, session_id: &str) -> PathBuf {
        self.root
            .path()
            .join("state/run-readers")
            .join(URL_SAFE_NO_PAD.encode(session_id))
    }

    fn evaluator_dir(&self, id: &Value) -> PathBuf {
        self.root
            .path()
            .join("state/run-evaluators")
            .join(id.as_str().unwrap())
    }

    fn run_worktrees_dir(&self, id: &Value) -> PathBuf {
        self.root
            .path()
            .join("state/run-worktrees")
            .join(id.as_str().unwrap())
    }

    fn has_base_ref(&self, id: &Value) -> bool {
        let ref_name = format!("refs/synchord/runs/{}", id.as_str().unwrap());
        std::process::Command::new("git")
            .args(["rev-parse", "--verify", "--quiet", &ref_name])
            .current_dir(self.workspace())
            .output()
            .unwrap()
            .status
            .success()
    }

    async fn wait_deleted_notice(&self, id: &Value) -> Value {
        timeout(Duration::from_secs(5), async {
            loop {
                if let Some(notice) = self
                    .deleted
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|n| n["runId"] == *id)
                    .cloned()
                {
                    return notice;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("run.deleted notification deadline")
    }
}

#[tokio::test]
async fn active_runs_and_active_workers_refuse_delete_until_stopped() {
    let h = Harness::new().await;

    // Unknown run is refused as not found.
    let missing = h
        .call("run.delete", json!({"runId": "missing-run"}))
        .await
        .unwrap_err();
    assert!(missing.contains("run not found"), "{missing}");

    // 1. Active competition (`status == "running"`).
    let comp = h
        .competition("Hold.", &["hold", "fixture"], Value::Null, Value::Null)
        .await;
    let comp_id = comp["runId"].clone();
    h.until(&comp_id, |r| r["members"][0]["status"] == "running")
        .await;
    let err = h
        .call("run.delete", json!({"runId": comp_id}))
        .await
        .unwrap_err();
    assert!(err.contains("Stop the run before deleting it."), "{err}");
    assert!(h.run_file(&comp_id).is_file());
    assert!(h.deleted.lock().unwrap().is_empty());
    h.rpc("run.stop", json!({"runId": comp_id, "memberId": null}))
        .await;
    h.finished(&comp_id).await;

    // 2. Completed competition with an active gathering worker (`status == "completed"`,
    // worker still in `state.runs.workers`).
    let completed = h
        .competition(
            "Gather hold.\nEDIT candidate.txt :: good",
            &["fixture", "bad"],
            Value::Null,
            Value::Null,
        )
        .await;
    let gather_id = completed["runId"].clone();
    h.finished(&gather_id).await;
    h.rpc(
        "run.gather",
        json!({
            "runId": gather_id,
            "gatherer": {"agent": "codex", "model": "hold", "reasoningEffort": "low", "permissionMode": null}
        }),
    )
    .await;
    h.until(&gather_id, |r| r["gathering"]["gathererTurnId"].is_string())
        .await;
    let err = h
        .call("run.delete", json!({"runId": gather_id}))
        .await
        .unwrap_err();
    assert!(err.contains("Stop the run before deleting it."), "{err}");
    h.rpc("run.stop", json!({"runId": gather_id, "memberId": null}))
        .await;
    h.until(&gather_id, |r| {
        r["gathering"]["gatheredAtUnixMs"].is_number()
    })
    .await;

    // 3. Open idle discussion (`status == "running"`, no active worker).
    let disc = h.discussion(&["fixture", "fixture"]).await;
    let disc_id = disc["runId"].clone();
    let err = h
        .call("run.delete", json!({"runId": disc_id}))
        .await
        .unwrap_err();
    assert!(err.contains("Stop the run before deleting it."), "{err}");
    h.rpc("run.stop", json!({"runId": disc_id, "memberId": null}))
        .await;
    h.until(&disc_id, |r| r["status"] == "stopped").await;

    h.stop().await;
}

#[tokio::test]
async fn deleting_completed_competition_with_judge_and_gathering_removes_owned_state_preserves_origin_and_emits_notification()
 {
    let h = Harness::new().await;
    let origin = h.create_origin_session().await;
    let created = h
        .rpc(
            "run.createCompetition",
            json!({
                "workspacePath": h.workspace(),
                "originSessionId": origin,
                "task": "Write.\nEDIT candidate.txt :: good",
                "members": [
                    {"agent": "codex", "model": "fixture", "reasoningEffort": "low", "permissionMode": "agent-full-access"},
                    {"agent": "codex", "model": "bad", "reasoningEffort": "low", "permissionMode": "agent-full-access"}
                ],
                "checkCommand": {"command": "cat candidate.txt", "timeoutSeconds": 10},
                "judge": judge("judge")
            }),
        )
        .await["run"]
        .clone();
    let id = created["runId"].clone();
    h.finished(&id).await;
    h.rpc(
        "run.gather",
        json!({
            "runId": id,
            "gatherer": {"agent": "muse", "model": "fixture", "reasoningEffort": null, "permissionMode": null}
        }),
    )
    .await;
    let run = h
        .until(&id, |r| r["gathering"]["gatheredAtUnixMs"].is_number())
        .await;

    let m1_sid = run["members"][0]["sessionId"].as_str().unwrap().to_owned();
    let m2_sid = run["members"][1]["sessionId"].as_str().unwrap().to_owned();
    let judge_sid = run["judgeSessionId"].as_str().unwrap().to_owned();
    let gather_sid = run["gathering"]["gathererSessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let wt1 = PathBuf::from(run["members"][0]["worktreePath"].as_str().unwrap());
    let wt2 = PathBuf::from(run["members"][1]["worktreePath"].as_str().unwrap());
    let version_before = run["version"].as_u64().unwrap();

    // Verify all run-owned artifacts exist before deletion.
    assert!(h.run_file(&id).is_file());
    assert!(wt1.is_dir() && wt2.is_dir());
    assert!(h.has_base_ref(&id));
    assert!(h.reader_marker(&judge_sid).is_file());
    assert!(h.reader_marker(&gather_sid).is_file());
    assert!(h.evaluator_dir(&id).is_dir());
    let sessions_before = h.session_ids().await;
    for sid in [&origin, &m1_sid, &m2_sid, &judge_sid, &gather_sid] {
        assert!(sessions_before.contains(sid), "missing {sid} before delete");
    }

    // Reopen m1 as a live conversation before deleting to ensure run.delete
    // closes live owned sessions cleanly before tearing down worktrees.
    h.rpc(
        "session.open",
        json!({"sessionId": m1_sid, "deferStart": false}),
    )
    .await;

    let result = h.rpc("run.delete", json!({"runId": id})).await;
    assert_eq!(result["runId"], id);
    assert_eq!(result["deleted"], true, "{result}");
    assert_eq!(result["remaining"], json!([]));
    assert!(result.get("run").is_none());
    let deleted_sids: HashSet<String> = result["deletedSessionIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        deleted_sids,
        HashSet::from([
            m1_sid.clone(),
            m2_sid.clone(),
            judge_sid.clone(),
            gather_sid.clone()
        ])
    );
    assert!(!deleted_sids.contains(&origin));
    assert!(!result["retained"].as_array().unwrap().is_empty());
    assert_eq!(result["warnings"], json!([]));

    // Notification emitted with strictly newer version.
    let notice = h.wait_deleted_notice(&id).await;
    assert_eq!(notice["runId"], id);
    assert!(notice["version"].as_u64().unwrap() > version_before);

    // Record, worktrees, base ref, evaluator dir, readonly markers and owned sessions are gone.
    assert!(
        h.rpc("run.list", json!({})).await["runs"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(h.call("run.get", json!({"runId": id})).await.is_err());
    assert!(!h.run_file(&id).exists());
    assert!(!wt1.exists() && !wt2.exists());
    assert!(!h.run_worktrees_dir(&id).exists());
    assert!(!h.has_base_ref(&id));
    assert!(!h.evaluator_dir(&id).exists());
    assert!(!h.reader_marker(&judge_sid).exists());
    assert!(!h.reader_marker(&gather_sid).exists());

    // Origin conversation survives and remains usable; owned sessions are gone.
    let sessions_after = h.session_ids().await;
    assert_eq!(sessions_after, HashSet::from([origin.clone()]));
    assert!(
        h.call("session.snapshot", json!({"sessionId": m1_sid}))
            .await
            .is_err()
    );
    let reopened = h
        .rpc(
            "session.open",
            json!({"sessionId": origin, "deferStart": true}),
        )
        .await;
    assert_eq!(reopened["snapshot"]["sessionId"], origin);

    // Deletion persists across restart.
    let h = h.restart().await;
    assert!(
        h.rpc("run.list", json!({})).await["runs"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(h.session_ids().await, HashSet::from([origin]));
    h.stop().await;
}

#[tokio::test]
async fn deleting_multi_round_review_loop_and_discussion_removes_all_owned_sessions_and_readonly_markers()
 {
    let h = Harness::new().await;
    let origin = h.create_origin_session().await;

    // 1. Two-round review loop -> implementer + two distinct read-only reviewer sessions.
    let loop_created = h
        .rpc(
            "run.createReviewLoop",
            json!({
                "workspacePath": h.workspace(),
                "originSessionId": origin,
                "task": "LOOP_BLOCK_ONCE\nEDIT candidate.txt :: initial",
                "implementer": {"agent": "codex", "model": "fixture", "reasoningEffort": "low", "permissionMode": null},
                "reviewer": {"agent": "claude", "model": "default", "reasoningEffort": null, "permissionMode": null},
                "maxRounds": 2,
                "checkCommand": {"command": "cat candidate.txt", "timeoutSeconds": 10}
            }),
        )
        .await["run"]
        .clone();
    let loop_id = loop_created["runId"].clone();
    let loop_run = h.finished(&loop_id).await;
    let impl_sid = loop_run["members"][0]["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let rev1_sid = loop_run["reviewLoop"]["rounds"][0]["reviewerSessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let rev2_sid = loop_run["reviewLoop"]["rounds"][1]["reviewerSessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(rev1_sid, rev2_sid);
    assert!(h.reader_marker(&rev1_sid).is_file());
    assert!(h.reader_marker(&rev2_sid).is_file());

    let deleted_loop = h.rpc("run.delete", json!({"runId": loop_id})).await;
    assert_eq!(deleted_loop["deleted"], true, "{deleted_loop}");
    let deleted_loop_sids: HashSet<String> = deleted_loop["deletedSessionIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        deleted_loop_sids,
        HashSet::from([impl_sid, rev1_sid.clone(), rev2_sid.clone()])
    );
    assert!(!h.reader_marker(&rev1_sid).exists());
    assert!(!h.reader_marker(&rev2_sid).exists());
    assert!(!h.evaluator_dir(&loop_id).exists());
    assert!(!h.run_file(&loop_id).exists());
    h.wait_deleted_notice(&loop_id).await;
    assert_eq!(h.session_ids().await, HashSet::from([origin.clone()]));

    // 2. Discussion where m1 speaks and m2 never speaks.
    let disc_created = h
        .rpc(
            "run.createDiscussion",
            json!({
                "workspacePath": h.workspace(),
                "originSessionId": origin,
                "task": "Discuss delete",
                "members": [
                    {"agent": "codex", "model": "fixture", "reasoningEffort": null, "permissionMode": null},
                    {"agent": "claude", "model": "default", "reasoningEffort": null, "permissionMode": null}
                ]
            }),
        )
        .await["run"]
        .clone();
    let disc_id = disc_created["runId"].clone();
    h.until(&disc_id, |r| r["status"] == "running").await;
    h.rpc(
        "run.speak",
        json!({"runId": disc_id, "memberId": "m1", "requestId": "req-1", "message": "hello"}),
    )
    .await;
    h.until(&disc_id, |r| {
        r["status"] == "running"
            && r["discussion"]["activeRequestId"].is_null()
            && r["discussion"]["turns"].as_array().unwrap().len() == 1
    })
    .await;
    h.rpc("run.stop", json!({"runId": disc_id, "memberId": null}))
        .await;
    let stopped_disc = h.until(&disc_id, |r| r["status"] == "stopped").await;
    let m1_disc_sid = stopped_disc["members"][0]["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let wt1 = PathBuf::from(stopped_disc["members"][0]["worktreePath"].as_str().unwrap());
    let wt2 = PathBuf::from(stopped_disc["members"][1]["worktreePath"].as_str().unwrap());
    assert!(h.session_ids().await.contains(&m1_disc_sid));

    let deleted_disc = h.rpc("run.delete", json!({"runId": disc_id})).await;
    assert_eq!(deleted_disc["deleted"], true, "{deleted_disc}");
    assert_eq!(deleted_disc["deletedSessionIds"], json!([m1_disc_sid]));
    assert!(!wt1.exists() && !wt2.exists());
    assert!(!h.has_base_ref(&disc_id));
    assert!(!h.run_file(&disc_id).exists());
    h.wait_deleted_notice(&disc_id).await;

    // Origin conversation survived both deletions; no run remains.
    assert_eq!(h.session_ids().await, HashSet::from([origin]));
    assert!(
        h.rpc("run.list", json!({})).await["runs"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    h.stop().await;
}

#[tokio::test]
async fn adopted_runs_delete_without_touching_adopted_changes_both_before_and_after_discard() {
    let h = Harness::new().await;
    std::fs::write(h.workspace().join("src/lib.rs"), "fn staged() {}\n").unwrap();
    git(&h.workspace(), &["add", "src/lib.rs"]);
    let staged_before = git(&h.workspace(), &["diff", "--cached"]);

    // Case A: Adopted run deleted directly (worktrees still present).
    let run1 = h
        .competition(
            "Adopt then delete.\nEDIT candidate.txt :: good",
            &["fixture", "bad"],
            Value::Null,
            Value::Null,
        )
        .await;
    let id1 = run1["runId"].clone();
    let finished1 = h.finished(&id1).await;
    h.rpc("run.adopt", json!({"runId": id1, "memberId": "m1"}))
        .await;
    assert_eq!(
        std::fs::read_to_string(h.workspace().join("candidate.txt")).unwrap(),
        "good\n"
    );
    let del1 = h.rpc("run.delete", json!({"runId": id1})).await;
    assert_eq!(del1["deleted"], true, "{del1}");
    assert_eq!(
        std::fs::read_to_string(h.workspace().join("candidate.txt")).unwrap(),
        "good\n"
    );
    assert_eq!(git(&h.workspace(), &["diff", "--cached"]), staged_before);
    assert_eq!(git(&h.workspace(), &["rev-list", "--count", "HEAD"]), "1");
    for member in finished1["members"].as_array().unwrap() {
        assert!(!Path::new(member["worktreePath"].as_str().unwrap()).exists());
    }
    assert!(!h.run_file(&id1).exists());
    h.wait_deleted_notice(&id1).await;

    // Case B: Adopted AND already discarded run can still be deleted.
    let run2 = h
        .competition(
            "Adopt discard delete.\nEDIT second.txt :: kept",
            &["fixture", "bad"],
            Value::Null,
            Value::Null,
        )
        .await;
    let id2 = run2["runId"].clone();
    h.finished(&id2).await;
    h.rpc("run.adopt", json!({"runId": id2, "memberId": "m1"}))
        .await;
    h.rpc("run.discard", json!({"runId": id2})).await;
    let del2 = h.rpc("run.delete", json!({"runId": id2})).await;
    assert_eq!(del2["deleted"], true, "{del2}");
    assert_eq!(
        std::fs::read_to_string(h.workspace().join("second.txt")).unwrap(),
        "kept\n"
    );
    assert!(!h.run_file(&id2).exists());
    h.wait_deleted_notice(&id2).await;
    assert!(
        h.rpc("run.list", json!({})).await["runs"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(h.session_ids().await.is_empty());
    h.stop().await;
}

#[tokio::test]
async fn partial_deletion_failure_keeps_retryable_state_reports_remaining_and_retries_cleanly() {
    let h = Harness::new().await;
    let origin = h.create_origin_session().await;

    // Subcase A: Worktree m2 cannot be removed -> m1 removed, m2/base/sessions/record retained.
    let created = h
        .rpc(
            "run.createCompetition",
            json!({
                "workspacePath": h.workspace(),
                "originSessionId": origin,
                "task": "Partial worktree failure.\nEDIT candidate.txt :: good",
                "members": [
                    {"agent": "codex", "model": "fixture", "reasoningEffort": "low", "permissionMode": "agent-full-access"},
                    {"agent": "codex", "model": "bad", "reasoningEffort": "low", "permissionMode": "agent-full-access"}
                ],
                "checkCommand": null,
                "judge": null
            }),
        )
        .await["run"]
        .clone();
    let id = created["runId"].clone();
    let run = h.finished(&id).await;
    let m1_sid = run["members"][0]["sessionId"].as_str().unwrap().to_owned();
    let m2_sid = run["members"][1]["sessionId"].as_str().unwrap().to_owned();
    let wt1 = PathBuf::from(run["members"][0]["worktreePath"].as_str().unwrap());
    let wt2 = PathBuf::from(run["members"][1]["worktreePath"].as_str().unwrap());

    let locked = wt2.join("locked");
    std::fs::create_dir_all(&locked).unwrap();
    std::fs::write(locked.join("pin.txt"), "cannot remove").unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();

    let partial = h.rpc("run.delete", json!({"runId": id})).await;
    assert_eq!(partial["deleted"], false, "{partial}");
    assert_eq!(partial["deletedSessionIds"], json!([]));
    assert!(partial["run"].is_object());
    let remaining = partial["remaining"].as_array().unwrap();
    assert!(
        remaining
            .iter()
            .any(|item| item["kind"] == "worktree" && item["id"] == "m2"),
        "{partial}"
    );
    assert!(
        remaining.iter().any(|item| item["kind"] == "run_base"),
        "{partial}"
    );
    assert!(
        remaining
            .iter()
            .any(|item| item["kind"] == "session" && item["id"] == m1_sid),
        "{partial}"
    );
    assert!(
        remaining
            .iter()
            .any(|item| item["kind"] == "session" && item["id"] == m2_sid),
        "{partial}"
    );
    assert!(
        remaining
            .iter()
            .any(|item| item["kind"] == "run_record" && item["id"] == id),
        "{partial}"
    );
    // m1 was removed; m2, base, owned sessions and record stay intact; no run.deleted emitted.
    assert!(!wt1.exists());
    assert!(wt2.exists());
    assert!(h.has_base_ref(&id));
    assert!(h.run_file(&id).is_file());
    assert_eq!(h.run(&id).await["runId"], id);
    let sessions_mid = h.session_ids().await;
    assert!(sessions_mid.contains(&m1_sid) && sessions_mid.contains(&m2_sid));
    assert!(sessions_mid.contains(&origin));
    assert!(h.deleted.lock().unwrap().is_empty());

    // Survives restart and retries cleanly once the worktree lock is lifted.
    let h = h.restart().await;
    assert_eq!(h.run(&id).await["runId"], id);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();

    let retried = h.rpc("run.delete", json!({"runId": id})).await;
    assert_eq!(retried["deleted"], true, "{retried}");
    assert_eq!(retried["remaining"], json!([]));
    assert!(!wt2.exists());
    assert!(!h.has_base_ref(&id));
    assert!(!h.run_file(&id).exists());
    assert_eq!(h.session_ids().await, HashSet::from([origin.clone()]));
    h.wait_deleted_notice(&id).await;

    // Subcase B: Read-only marker cannot be removed after sessions are deleted ->
    // must report deleted=false, list deletedSessionIds + remaining marker & record, and retry cleanly.
    let judged = h
        .competition(
            "Marker failure.\nEDIT candidate.txt :: good",
            &["fixture", "bad"],
            Value::Null,
            judge("judge"),
        )
        .await;
    let judged_id = judged["runId"].clone();
    let judged_done = h.finished(&judged_id).await;
    let judge_sid = judged_done["judgeSessionId"].as_str().unwrap().to_owned();
    let readers_dir = h.root.path().join("state/run-readers");
    std::fs::set_permissions(&readers_dir, std::fs::Permissions::from_mode(0o555)).unwrap();

    let marker_partial = h.rpc("run.delete", json!({"runId": judged_id})).await;
    assert_eq!(marker_partial["deleted"], false, "{marker_partial}");
    assert_eq!(
        marker_partial["deletedSessionIds"]
            .as_array()
            .unwrap()
            .len(),
        3,
        "{marker_partial}"
    );
    let marker_remaining = marker_partial["remaining"].as_array().unwrap();
    assert!(
        marker_remaining
            .iter()
            .any(|item| item["kind"] == "read_only_marker" && item["id"] == judge_sid),
        "{marker_partial}"
    );
    assert!(
        marker_remaining
            .iter()
            .any(|item| item["kind"] == "run_record" && item["id"] == judged_id),
        "{marker_partial}"
    );
    assert_eq!(h.run(&judged_id).await["status"], "discarded");
    assert!(h.run_file(&judged_id).is_file());
    assert!(
        !h.deleted
            .lock()
            .unwrap()
            .iter()
            .any(|n| n["runId"] == judged_id)
    );

    std::fs::set_permissions(&readers_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    let marker_retried = h.rpc("run.delete", json!({"runId": judged_id})).await;
    assert_eq!(marker_retried["deleted"], true, "{marker_retried}");
    assert_eq!(marker_retried["deletedSessionIds"], json!([]));
    assert_eq!(marker_retried["remaining"], json!([]));
    assert!(!h.reader_marker(&judge_sid).exists());
    assert!(!h.run_file(&judged_id).exists());
    h.wait_deleted_notice(&judged_id).await;

    // Subcase C: Record file cannot be removed -> record stays in memory & on disk, retries cleanly.
    let rec_run = h
        .competition(
            "Record file failure.",
            &["fixture", "fixture"],
            Value::Null,
            Value::Null,
        )
        .await;
    let rec_id = rec_run["runId"].clone();
    h.finished(&rec_id).await;
    h.rpc("run.discard", json!({"runId": rec_id})).await;
    let runs_dir = h.root.path().join("state/runs");
    std::fs::set_permissions(&runs_dir, std::fs::Permissions::from_mode(0o555)).unwrap();

    let rec_partial = h.rpc("run.delete", json!({"runId": rec_id})).await;
    assert_eq!(rec_partial["deleted"], false, "{rec_partial}");
    assert!(
        rec_partial["remaining"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["kind"] == "run_record" && item["id"] == rec_id),
        "{rec_partial}"
    );
    assert!(h.run_file(&rec_id).is_file());
    assert_eq!(h.run(&rec_id).await["runId"], rec_id);
    assert!(
        !h.deleted
            .lock()
            .unwrap()
            .iter()
            .any(|n| n["runId"] == rec_id)
    );

    std::fs::set_permissions(&runs_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    let rec_retried = h.rpc("run.delete", json!({"runId": rec_id})).await;
    assert_eq!(rec_retried["deleted"], true, "{rec_retried}");
    assert!(!h.run_file(&rec_id).exists());
    h.wait_deleted_notice(&rec_id).await;
    assert_eq!(h.session_ids().await, HashSet::from([origin]));

    h.stop().await;
}
