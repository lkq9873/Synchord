use super::*;

impl Harness {
    pub(super) async fn discussion(&self, models: &[&str]) -> Value {
        let members: Vec<_> = models
            .iter()
            .map(|model| {
                json!({"agent":if *model == "claude" {"claude"} else {"codex"},
                "model":if *model == "claude" {"default"} else {*model},
                "reasoningEffort":null,"permissionMode":null})
            })
            .collect();
        let run = self.rpc("run.createDiscussion", json!({"workspacePath":self.workspace(),
            "originSessionId":"origin-discussion","task":"Unique discussion topic","members":members})).await["run"].clone();
        self.discussion_idle(&run["runId"], 0).await
    }

    async fn discussion_idle(&self, id: &Value, count: usize) -> Value {
        self.until(id, |r| {
            r["status"] == "running"
                && r["discussion"]["activeRequestId"].is_null()
                && r["discussion"]["turns"]
                    .as_array()
                    .is_some_and(|t| t.len() == count)
        })
        .await
    }

    async fn speak(&self, id: &Value, member: &str, request: &str, message: Value) -> Value {
        self.rpc(
            "run.speak",
            json!({"runId":id,"memberId":member,"requestId":request,"message":message}),
        )
        .await["run"]
            .clone()
    }

    pub(super) fn discussion_native_turns(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("run-codex-requests.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|q| q["method"] == "turn/start")
            .collect()
    }
}

fn input(request: &Value) -> Value {
    let text = request["params"]["input"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["text"].as_str())
        .collect::<String>();
    serde_json::from_str(
        text.split("New input since you last spoke (JSON):\n")
            .nth(1)
            .unwrap(),
    )
    .unwrap()
}

#[tokio::test]
async fn people_choose_every_speaker_and_each_native_conversation_receives_only_unseen_input() {
    let h = Harness::new().await;
    let run = h.discussion(&["fixture", "claude", "fixture"]).await;
    let id = &run["runId"];
    assert!(h.discussion_native_turns().is_empty());
    assert_eq!(run["originSessionId"], "origin-discussion");
    assert!(
        run["members"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["status"] == "ready" && m["sessionId"].is_null())
    );
    h.speak(id, "m1", "first", json!("alpha")).await;
    let first = h.discussion_idle(id, 1).await;
    assert!(
        first["discussion"]["turns"][0]["reply"]
            .as_str()
            .unwrap()
            .contains("@m2")
    );
    let turns = h.discussion_native_turns();
    assert_eq!(turns.len(), 1);
    assert_eq!(
        input(&turns[0]),
        json!({"task":"Unique discussion topic","newContributions":[],"message":"alpha"})
    );
    let first_session = first["members"][0]["sessionId"].clone();
    let native = turns[0]["params"]["threadId"].clone();
    h.speak(id, "m1", "first", json!("alpha")).await;
    assert_eq!(h.discussion_native_turns().len(), 1);
    assert!(
        h.call(
            "run.speak",
            json!({"runId":id,"memberId":"m2","requestId":"first","message":"alpha"})
        )
        .await
        .is_err()
    );
    h.speak(id, "m2", "second", json!("beta")).await;
    h.discussion_idle(id, 2).await;
    h.speak(id, "m1", "third", json!("gamma")).await;
    let third = h.discussion_idle(id, 3).await;
    let turns = h.discussion_native_turns();
    assert_eq!(turns.len(), 2);
    assert_eq!(turns[1]["params"]["threadId"], native);
    let new_input = input(&turns[1]);
    assert!(new_input["task"].is_null());
    assert_eq!(new_input["message"], "gamma");
    assert_eq!(new_input["newContributions"].as_array().unwrap().len(), 1);
    assert_eq!(new_input["newContributions"][0]["memberId"], "m2");
    assert_eq!(new_input["newContributions"][0]["message"], "beta");
    assert_eq!(third["members"][0]["sessionId"], first_session);
    let ledger = &third["discussion"]["turns"][2];
    assert_eq!(ledger["sentAfterTurn"], 1);
    assert_eq!(ledger["sentThroughTurn"], 2);
    assert_eq!(ledger["taskIncluded"], false);
    assert_eq!(ledger["delivered"], true);
    h.speak(id, "m3", "fourth", Value::Null).await;
    h.discussion_idle(id, 4).await;
    assert_eq!(h.discussion_native_turns().len(), 3);
    assert_eq!(
        input(&h.discussion_native_turns()[2])["newContributions"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert!(h.call("run.judge", json!({"runId":id})).await.is_err());
    h.rpc("run.stop", json!({"runId":id,"memberId":null})).await;
    let stopped = h.until(id, |r| r["status"] == "stopped").await;
    assert_eq!(stopped["discussion"]["turns"].as_array().unwrap().len(), 4);
    let worktree = Path::new(stopped["members"][0]["worktreePath"].as_str().unwrap());
    std::fs::write(
        worktree.join("proposal.txt"),
        "Inspected without another model turn.\n",
    )
    .unwrap();
    assert!(
        h.call("run.adopt", json!({"runId":id,"memberId":"m1"}))
            .await
            .is_err()
    );
    h.rpc("run.resume", json!({"runId":id})).await;
    assert_eq!(h.discussion_native_turns().len(), 3);
    h.rpc("run.stop", json!({"runId":id,"memberId":null})).await;
    h.rpc("run.adopt", json!({"runId":id,"memberId":"m1"}))
        .await;
    assert_eq!(
        std::fs::read_to_string(h.workspace().join("proposal.txt")).unwrap(),
        "Inspected without another model turn.\n"
    );
    h.rpc("run.discard", json!({"runId":id})).await;
    assert!(h.call("run.resume", json!({"runId":id})).await.is_err());
    h.stop().await;
}

#[tokio::test]
async fn a_speaker_blocks_other_turns_until_stopped_and_resume_never_chooses_someone() {
    let h = Harness::new().await;
    let run = h.discussion(&["hold", "fixture"]).await;
    let id = &run["runId"];
    h.speak(id, "m1", "held", Value::Null).await;
    let active = h
        .until(id, |r| r["discussion"]["turns"][0]["turnId"].is_string())
        .await;
    assert_eq!(active["discussion"]["activeRequestId"], "held");
    assert!(
        h.call(
            "run.speak",
            json!({"runId":id,"memberId":"m2","requestId":"second","message":null})
        )
        .await
        .is_err()
    );
    assert!(
        h.call(
            "turn.start",
            json!({"sessionId":active["members"][0]["sessionId"],"prompt":"Bypass the discussion"})
        )
        .await
        .is_err()
    );
    h.speak(id, "m1", "held", Value::Null).await;
    let resumed = h.rpc("run.resume", json!({"runId":id})).await;
    assert_eq!(resumed["run"]["discussion"]["activeRequestId"], "held");
    assert_eq!(h.discussion_native_turns().len(), 1);
    h.rpc("run.stop", json!({"runId":id,"memberId":"m1"})).await;
    let stopped = h.until(id, |r| r["status"] == "stopped").await;
    assert!(stopped["discussion"]["activeRequestId"].is_null());
    assert_eq!(stopped["discussion"]["turns"][0]["status"], "stopped");
    h.rpc("run.resume", json!({"runId":id})).await;
    assert_eq!(h.discussion_native_turns().len(), 1);
    h.speak(id, "m2", "second", Value::Null).await;
    h.discussion_idle(id, 2).await;
    assert_eq!(h.discussion_native_turns().len(), 2);
    h.rpc("run.stop", json!({"runId":id,"memberId":null})).await;
    h.stop().await;
}

#[tokio::test]
async fn restart_retains_discussion_identity_and_recovers_a_turn_acknowledgment_from_the_journal() {
    let h = Harness::new().await;
    let run = h.discussion(&["fixture", "fixture"]).await;
    let id = run["runId"].clone();
    h.speak(&id, "m1", "first", Value::Null).await;
    let before = h.discussion_idle(&id, 1).await;
    let h = h.restart().await;
    assert_eq!(h.run(&id).await["status"], "interrupted");
    let resumed = h.rpc("run.resume", json!({"runId":id})).await;
    assert_eq!(resumed["run"]["discussion"], before["discussion"]);
    assert_eq!(h.discussion_native_turns().len(), 1);
    assert!(
        h.call(
            "run.speak",
            json!({"runId":id,"memberId":"m1","requestId":"second","message":null})
        )
        .await
        .is_err()
    );
    h.rpc(
        "session.open",
        json!({"sessionId":before["members"][0]["sessionId"],"deferStart":false}),
    )
    .await;
    h.speak(&id, "m1", "second", Value::Null).await;
    let second = h.discussion_idle(&id, 2).await;
    let expected_turn = second["discussion"]["turns"][1]["turnId"].clone();
    assert_eq!(
        second["members"][0]["sessionId"],
        before["members"][0]["sessionId"]
    );
    let path = h
        .root
        .path()
        .join("state/runs")
        .join(format!("{}.json", id.as_str().unwrap()));
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let last = &mut saved["run"]["discussion"]["turns"][1];
    last["turnId"] = Value::Null;
    last["status"] = json!("running");
    last["delivered"] = json!(false);
    saved["run"]["discussion"]["activeRequestId"] = json!("second");
    std::fs::write(path, serde_json::to_vec(&saved).unwrap()).unwrap();
    let h = h.restart().await;
    let recovered = h.run(&id).await;
    assert_eq!(recovered["discussion"]["turns"][1]["turnId"], expected_turn);
    assert_eq!(recovered["discussion"]["turns"][1]["status"], "completed");
    assert_eq!(recovered["discussion"]["turns"][1]["delivered"], true);
    h.rpc("run.resume", json!({"runId":id})).await;
    h.speak(&id, "m1", "second", Value::Null).await;
    assert_eq!(h.discussion_native_turns().len(), 2);
    h.rpc("run.stop", json!({"runId":id,"memberId":null})).await;
    h.stop().await;
}

#[tokio::test]
async fn an_interrupted_discussion_never_replays_an_unfinished_prompt_or_replaces_its_speaker() {
    let mut h = Harness::new().await;
    let run = h.discussion(&["hold", "fixture"]).await;
    let id = run["runId"].clone();
    h.speak(&id, "m1", "held", Value::Null).await;
    let before = h
        .until(&id, |r| r["discussion"]["turns"][0]["turnId"].is_string())
        .await;
    h.child.kill().await.unwrap();
    h.child.wait().await.unwrap();
    let h = Harness::start(h.root).await;
    let resumed = h.rpc("run.resume", json!({"runId":id})).await;
    assert_eq!(resumed["run"]["status"], "interrupted");
    assert_eq!(
        resumed["run"]["members"][0]["sessionId"],
        before["members"][0]["sessionId"]
    );
    assert_eq!(
        resumed["run"]["discussion"]["turns"][0]["turnId"],
        before["discussion"]["turns"][0]["turnId"]
    );
    assert_eq!(h.discussion_native_turns().len(), 1);
    h.rpc("run.stop", json!({"runId":id,"memberId":"m1"})).await;
    h.rpc("run.resume", json!({"runId":id})).await;
    h.speak(&id, "m2", "second", Value::Null).await;
    h.discussion_idle(&id, 2).await;
    assert_eq!(h.discussion_native_turns().len(), 2);
    h.rpc("run.stop", json!({"runId":id,"memberId":null})).await;
    h.stop().await;
}

#[tokio::test]
async fn stopping_an_input_that_was_never_sent_allows_a_new_choice_without_losing_the_persons_words()
 {
    let h = Harness::new().await;
    let run = h.discussion(&["fixture", "fixture"]).await;
    let id = run["runId"].clone();
    let path = h
        .root
        .path()
        .join("state/runs")
        .join(format!("{}.json", id.as_str().unwrap()));
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    saved["run"]["discussion"]["activeRequestId"] = json!("not-sent");
    saved["run"]["discussion"]["turns"] = json!([{"number":1,"requestId":"not-sent","memberId":"m1",
        "sessionId":null,"turnId":null,"status":"preparing","sentAfterTurn":0,"sentThroughTurn":0,
        "taskIncluded":true,"delivered":false,"message":"pre-send message","reply":null,"replyTruncated":false,"detail":null}]);
    std::fs::write(path, serde_json::to_vec(&saved).unwrap()).unwrap();
    let h = h.restart().await;
    h.rpc("run.stop", json!({"runId":id,"memberId":null})).await;
    let resumed = h.rpc("run.resume", json!({"runId":id})).await;
    assert_eq!(resumed["run"]["status"], "running");
    assert!(h.discussion_native_turns().is_empty());
    h.speak(&id, "m2", "next", Value::Null).await;
    h.discussion_idle(&id, 2).await;
    let turns = h.discussion_native_turns();
    assert_eq!(turns.len(), 1);
    assert_eq!(
        input(&turns[0])["newContributions"][0]["message"],
        "pre-send message"
    );
    h.rpc("run.stop", json!({"runId":id,"memberId":null})).await;
    h.stop().await;
}

#[tokio::test]
async fn discussion_bounds_and_concurrent_presses_cannot_start_two_speakers() {
    let h = Harness::new().await;
    let capabilities = h.rpc("run.capabilities", json!({})).await;
    assert_eq!(capabilities["minDiscussionMembers"], 2);
    assert_eq!(capabilities["maxDiscussionMembers"], 5);
    for count in [1, 6] {
        assert!(
            h.call(
                "run.createDiscussion",
                json!({"workspacePath":h.workspace(),"task":"Discuss",
            "members":vec![json!({"agent":"codex","model":"fixture"});count]})
            )
            .await
            .is_err()
        );
    }
    assert!(
        h.rpc("run.list", json!({})).await["runs"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let run = h.discussion(&["hold", "hold"]).await;
    let id = &run["runId"];
    let (a, b) = tokio::join!(
        h.call(
            "run.speak",
            json!({"runId":id,"memberId":"m1","requestId":"a","message":null})
        ),
        h.call(
            "run.speak",
            json!({"runId":id,"memberId":"m2","requestId":"b","message":null})
        ),
    );
    assert_ne!(a.is_ok(), b.is_ok());
    h.until(id, |r| r["discussion"]["turns"][0]["turnId"].is_string())
        .await;
    assert_eq!(h.discussion_native_turns().len(), 1);
    h.rpc("run.stop", json!({"runId":id,"memberId":null})).await;
    h.until(id, |r| r["status"] == "stopped").await;
    h.stop().await;
}
