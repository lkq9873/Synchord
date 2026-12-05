//! Persistent competition runs through the production service and stand-ins.
#![cfg(unix)]

#[path = "support/discussion_runs.rs"]
mod discussion_runs;

#[path = "support/run_deletion.rs"]
mod run_deletion;

#[path = "support/run_events.rs"]
mod run_events;

use serde_json::{Value, json};
use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};
use synchord_protocol::{RpcClient, RpcInbound, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
    changes: Arc<Mutex<Vec<Value>>>,
    invalidations: Arc<Mutex<Vec<Value>>>,
    deleted: Arc<Mutex<Vec<Value>>>,
    approvals: Arc<Mutex<Vec<Value>>>,
}

fn install(root: &Path, name: &str, source: &str) -> PathBuf {
    let path = root.join(name);
    std::fs::write(&path, source).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn git(cwd: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

impl Harness {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let work = root.path().join("work");
        std::fs::create_dir_all(work.join("src")).unwrap();
        std::fs::write(work.join("src/lib.rs"), "fn one() {}\n").unwrap();
        git(&work, &["init", "--quiet", "--initial-branch=main"]);
        git(&work, &["add", "--all"]);
        git(&work, &["commit", "--quiet", "-m", "first"]);
        Self::start(root).await
    }

    async fn start(root: tempfile::TempDir) -> Self {
        Self::start_with(root, &[]).await
    }

    /// As `start`, with more of the service's environment set.
    async fn start_with(root: tempfile::TempDir, environment: &[(&str, &str)]) -> Self {
        let claude = install(
            root.path(),
            "claude",
            include_str!("fixtures/run-claude.py"),
        );
        let codex = install(root.path(), "codex", include_str!("fixtures/run-codex.py"));
        // Grok Build and Muse Code share their CLI peer; Antigravity uses
        // the local desktop service, including cancellation and persisted IDs.
        let others = include_str!("fixtures/review-agents.py");
        let (grok, muse) = (
            install(root.path(), "grok", others),
            install(root.path(), "muse", others),
        );
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_CLAUDE_PATH", &claude)
            .env("SYNCHORD_CODEX_PATH", &codex)
            .env("SYNCHORD_GROK_PATH", &grok)
            .env("SYNCHORD_MUSE_PATH", &muse)
            .env(
                "SYNCHORD_ANTIGRAVITY_SERVER_PATH",
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/fixtures/antigravity-server.py"),
            )
            .env("SYNCHORD_FIXTURE_REVIEW", "1")
            .env("SYNCHORD_SESSION_LAUNCH_TIMEOUT_MS", "20000")
            .envs(environment.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, mut inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        let changes = Arc::new(Mutex::new(Vec::new()));
        let invalidations = Arc::new(Mutex::new(Vec::new()));
        let deleted = Arc::new(Mutex::new(Vec::new()));
        let approvals = Arc::new(Mutex::new(Vec::new()));
        let (recorded, answers, asked) = (changes.clone(), client.clone(), approvals.clone());
        let compact = invalidations.clone();
        let removals = deleted.clone();
        tokio::spawn(async move {
            while let Some(inbound) = inbox.recv().await {
                match inbound {
                    RpcInbound::Notification(notification)
                        if notification.method == "run.changed" =>
                    {
                        recorded
                            .lock()
                            .unwrap()
                            .push(notification.params["run"].clone());
                    }
                    RpcInbound::Notification(notification)
                        if notification.method == "run.invalidated" =>
                    {
                        compact.lock().unwrap().push(notification.params);
                    }
                    RpcInbound::Notification(notification)
                        if notification.method == "run.deleted" =>
                    {
                        removals.lock().unwrap().push(notification.params);
                    }
                    RpcInbound::Request(request) => {
                        if request.method == "approval.request" {
                            asked.lock().unwrap().push(request.params.clone());
                        }
                        let _ = answers
                            .respond_error(request.id, -32601, "not handled by this test")
                            .await;
                    }
                    _ => {}
                }
            }
        });
        Self {
            root,
            child,
            client,
            changes,
            invalidations,
            deleted,
            approvals,
        }
    }

    /// Stop the service and start another on the same state.
    async fn restart(mut self) -> Self {
        let _ = self.call("agentd.shutdown", json!({})).await;
        let _ = timeout(Duration::from_secs(5), self.child.wait()).await;
        Self::start(self.root).await
    }

    async fn stop(mut self) {
        let _ = self.call("agentd.shutdown", json!({})).await;
        let _ = timeout(Duration::from_secs(5), self.child.wait()).await;
    }

    fn workspace(&self) -> PathBuf {
        self.root.path().join("work")
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        timeout(Duration::from_secs(30), self.client.call(method, params))
            .await
            .unwrap_or_else(|_| panic!("{method} deadline"))
            .map_err(|error| error.to_string())
    }

    async fn rpc(&self, method: &str, params: Value) -> Value {
        // A run that stopped or ended a moment ago still lets its worker go;
        // what is asked of it in that moment is refused, as these say.
        const LETTING_GO: [&str; 3] = [
            "still stopping",
            "Stop the run before deleting it",
            "already being gathered",
        ];
        for _ in 0..200 {
            match self.call(method, params.clone()).await {
                Err(error) if LETTING_GO.iter().any(|said| error.contains(said)) => {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                answered => {
                    return answered.unwrap_or_else(|error| panic!("{method} failed: {error}"));
                }
            }
        }
        panic!("{method}: the run never let its worker go")
    }

    async fn competition(&self, task: &str, models: &[&str], check: Value, judge: Value) -> Value {
        self.rpc("run.createCompetition", json!({"workspacePath": self.workspace(), "task": task,
            "members": models.iter().map(|model| json!({"agent":"codex", "model":model, "reasoningEffort":"low", "permissionMode":"agent-full-access"})).collect::<Vec<_>>(),
            "checkCommand":check, "judge":judge})).await["run"].clone()
    }
    async fn run(&self, id: &Value) -> Value {
        self.rpc("run.get", json!({"runId": id})).await["run"].clone()
    }
    async fn until(&self, id: &Value, ready: impl Fn(&Value) -> bool) -> Value {
        timeout(Duration::from_secs(40), async {
            loop {
                let run = self.run(id).await;
                if ready(&run) {
                    return run;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("run deadline")
    }
    async fn finished(&self, id: &Value) -> Value {
        self.until(id, |r| {
            matches!(
                r["status"].as_str(),
                Some("completed" | "stopped" | "failed")
            )
        })
        .await
    }
}

fn judge(model: &str) -> Value {
    json!({"agent":"codex", "model":model, "reasoningEffort":"low", "permissionMode":null})
}

#[tokio::test]
async fn origin_conversation_survives_notifications_reads_restart_and_legacy_records() {
    let h = Harness::new().await;
    let origin = "origin-conversation";
    let member =
        json!({"agent":"codex","model":"fixture","reasoningEffort":"low","permissionMode":null});
    let mut ids = Vec::new();
    for (method, mut params) in [
        (
            "run.createCompetition",
            json!({"members":[member.clone(),member.clone()],"judge":null}),
        ),
        (
            "run.createReviewLoop",
            json!({"implementer":member,"reviewer":{"agent":"claude","model":"default"},"maxRounds":1}),
        ),
    ] {
        params["workspacePath"] = json!(h.workspace());
        params["originSessionId"] = json!(origin);
        params["task"] = json!("Write.\nEDIT candidate.txt :: initial");
        let created = h.rpc(method, params).await;
        assert_eq!(created["run"]["originSessionId"], origin);
        let id = created["run"]["runId"].clone();
        assert_eq!(h.finished(&id).await["originSessionId"], origin);
        ids.push(id);
    }
    let listed = h.rpc("run.list", json!({})).await;
    assert_eq!(listed["runs"].as_array().unwrap().len(), 2);
    for run in listed["runs"].as_array().unwrap() {
        assert_eq!(run["originSessionId"], origin);
    }
    let first = h
        .rpc("run.list", json!({"workspacePath":h.workspace(),"limit":1}))
        .await;
    assert_eq!(first["runs"], json!([listed["runs"][0]]));
    let cursor = first["nextAfterRunId"].clone();
    let second = h
        .rpc(
            "run.list",
            json!({"workspacePath":h.workspace(),"limit":1,"afterRunId":cursor}),
        )
        .await;
    assert_eq!(second["runs"], json!([listed["runs"][1]]));
    assert!(second.get("nextAfterRunId").is_none());
    for id in &ids {
        let changes = h.changes.lock().unwrap();
        let notifications: Vec<_> = changes.iter().filter(|r| r["runId"] == *id).collect();
        assert!(!notifications.is_empty());
        assert!(notifications.iter().all(|r| r["originSessionId"] == origin));
    }
    let h = h.restart().await;
    assert_eq!(
        h.rpc("run.list", json!({"limit":1,"afterRunId":cursor}))
            .await,
        second
    );
    for id in &ids {
        assert_eq!(h.run(id).await["originSessionId"], origin);
    }
    // Simulate a record from before the additive field, alongside a new record.
    let path = h
        .root
        .path()
        .join("state/runs")
        .join(format!("{}.json", ids[0].as_str().unwrap()));
    let mut legacy: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    legacy["run"]
        .as_object_mut()
        .unwrap()
        .remove("originSessionId");
    std::fs::write(path, serde_json::to_vec(&legacy).unwrap()).unwrap();
    let h = h.restart().await;
    assert!(h.run(&ids[0]).await["originSessionId"].is_null());
    assert_eq!(h.run(&ids[1]).await["originSessionId"], origin);
    h.stop().await;
}

#[tokio::test]
async fn isolated_versions_are_checked_ranked_persisted_and_adopted_without_staging() {
    let h = Harness::new().await;
    std::fs::write(h.workspace().join("local.txt"), "local untracked\n").unwrap();
    std::fs::write(h.workspace().join("src/lib.rs"), "fn staged() {}\n").unwrap();
    git(&h.workspace(), &["add", "src/lib.rs"]);
    let staged = git(&h.workspace(), &["diff", "--cached"]);
    let run = h.competition("Make candidate.\nEDIT candidate.txt :: good", &["fixture", "bad"], json!({"command":"cat candidate.txt; test \"$(cat candidate.txt)\" = good", "timeoutSeconds":10}), Value::Null).await;
    let id = run["runId"].clone();
    let run = h.finished(&id).await;
    assert_eq!(run["status"], "completed");
    assert_eq!(run["members"][0]["check"]["exitCode"], 0);
    assert_eq!(run["members"][1]["check"]["exitCode"], 1);
    assert_eq!(run["verdict"]["source"], "checks");
    assert_eq!(run["verdict"]["ranking"][0]["memberId"], "m1");
    for member in run["members"].as_array().unwrap() {
        let path = Path::new(member["worktreePath"].as_str().unwrap());
        assert_eq!(
            std::fs::read_to_string(path.join("local.txt")).unwrap(),
            "local untracked\n"
        );
        assert_eq!(
            std::fs::read_to_string(path.join("src/lib.rs")).unwrap(),
            "fn staged() {}\n"
        );
        assert_eq!(member["changes"]["files"][0]["path"], "candidate.txt");
    }
    assert!(!h.workspace().join("candidate.txt").exists());
    let h = h.restart().await;
    let saved = h.run(&id).await;
    assert_eq!(saved["verdict"], run["verdict"]);
    // Both the uncommitted base and its merge remain usable after pruning.
    git(&h.workspace(), &["gc", "--prune=now", "--quiet"]);
    let adopted = h
        .rpc("run.adopt", json!({"runId":id,"memberId":"m1"}))
        .await;
    assert_eq!(
        adopted["run"]["adoption"]["merge"]["changed"][0],
        "candidate.txt"
    );
    assert_eq!(
        std::fs::read_to_string(h.workspace().join("candidate.txt")).unwrap(),
        "good\n"
    );
    assert_eq!(git(&h.workspace(), &["diff", "--cached"]), staged);
    assert_eq!(git(&h.workspace(), &["rev-list", "--count", "HEAD"]), "1");
    assert!(Path::new(saved["members"][1]["worktreePath"].as_str().unwrap()).is_dir());
    let session = saved["members"][0]["sessionId"].clone();
    h.rpc("run.discard", json!({"runId":id})).await;
    for member in saved["members"].as_array().unwrap() {
        assert!(!Path::new(member["worktreePath"].as_str().unwrap()).exists());
    }
    let opened = h
        .rpc(
            "session.open",
            json!({"sessionId":session,"deferStart":true}),
        )
        .await;
    assert!(
        opened["unavailableReason"]
            .as_str()
            .unwrap()
            .contains("discarded")
    );
    h.stop().await;
}

#[tokio::test]
async fn a_readonly_judge_keeps_exact_reasons_and_invalid_json_falls_back_to_checks() {
    let h = Harness::new().await;
    for (model, source) in [("judge", "judge"), ("invalid", "checks")] {
        let run = h
            .competition(
                "Compare.\nEDIT candidate.txt :: good",
                &["fixture", "bad"],
                json!({"command":"cat candidate.txt", "timeoutSeconds":10}),
                judge(model),
            )
            .await;
        let id = run["runId"].clone();
        let run = h.finished(&id).await;
        assert_eq!(run["verdict"]["source"], source, "{run}");
        if source == "judge" {
            let raw: Value =
                serde_json::from_str(run["verdict"]["rawText"].as_str().unwrap()).unwrap();
            assert_eq!(raw["ranking"], run["verdict"]["ranking"]);
        } else {
            assert!(run["verdict"]["detail"].is_string());
        }
        let requests =
            std::fs::read_to_string(h.root.path().join("run-codex-requests.jsonl")).unwrap();
        let calls: Vec<Value> = requests
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let reader_start = calls
            .iter()
            .find(|c| {
                c["method"] == "thread/start"
                    && c["params"]["sandbox"] == "read-only"
                    && c["params"]["model"] == model
            })
            .unwrap();
        assert_eq!(reader_start["params"]["config"]["features.hooks"], false);
        let servers = &reader_start["params"]["config"]["mcp_servers"];
        for name in ["write-server", "server.with.dot", "server\"with\"quotes"] {
            assert_eq!(servers[name]["enabled"], false);
            assert_eq!(servers[name]["required"], false);
            assert_eq!(servers[name]["command"], "");
        }
        assert!(calls.iter().any(|c| c["method"] == "turn/start"
            && c["params"]["sandboxPolicy"]["type"] == "readOnly"
            && c["params"]["approvalPolicy"] == "never"));
        assert!(
            h.call(
                "turn.start",
                json!({"sessionId":run["judgeSessionId"],"prompt":"!touch escape.txt"})
            )
            .await
            .is_err()
        );
        assert!(!h.workspace().join("candidate.txt").exists());
    }
    h.stop().await;
}

#[tokio::test]
async fn stopping_one_member_and_a_failed_member_do_not_block_the_rest() {
    let h = Harness::new().await;
    let run = h
        .competition(
            "A bounded attempt.",
            &["hold", "fixture", "fail"],
            Value::Null,
            Value::Null,
        )
        .await;
    let id = run["runId"].clone();
    let active = h
        .until(&id, |r| r["members"][0]["status"] == "running")
        .await;
    assert!(
        h.call(
            "turn.start",
            json!({"sessionId":active["members"][0]["sessionId"],"prompt":"Extra"})
        )
        .await
        .is_err()
    );
    h.rpc("run.stop", json!({"runId":id,"memberId":"m1"})).await;
    let ended = h.finished(&id).await;
    assert_eq!(ended["status"], "completed");
    assert_eq!(ended["members"][0]["status"], "stopped");
    assert_eq!(ended["members"][1]["status"], "completed");
    assert_eq!(ended["members"][2]["status"], "failed");
    assert!(
        h.changes
            .lock()
            .unwrap()
            .iter()
            .any(|r| r["runId"] == id && r["members"][0]["status"] == "stopped")
    );
    h.stop().await;
}

#[tokio::test]
async fn checks_have_bounded_output_and_deadlines_and_stop_with_the_run() {
    let h = Harness::new().await;
    let run = h.competition("Output.", &["fixture", "fixture"], json!({"command":"python3 -c 'print(\"x\" * 100000); print(\"TAIL\")'", "timeoutSeconds":10}), Value::Null).await;
    let result = h.finished(&run["runId"]).await;
    let check = &result["members"][0]["check"];
    assert_eq!(check["status"], "passed");
    assert_eq!(check["outputTruncated"], true);
    assert!(check["stdoutTail"].as_str().unwrap().ends_with("TAIL\n"));
    assert!(check["stdoutTail"].as_str().unwrap().len() <= 16384);
    let run = h
        .competition(
            "Timeout.",
            &["fixture", "fixture"],
            json!({"command":"sleep 30", "timeoutSeconds":1}),
            Value::Null,
        )
        .await;
    let result = h.finished(&run["runId"]).await;
    assert_eq!(result["members"][0]["check"]["status"], "timed_out");
    let run = h
        .competition(
            "Stop check.",
            &["fixture", "fixture"],
            json!({"command":"sleep 30", "timeoutSeconds":30}),
            Value::Null,
        )
        .await;
    h.until(&run["runId"], |r| r["members"][0]["status"] == "checking")
        .await;
    h.rpc("run.stop", json!({"runId":run["runId"],"memberId":null}))
        .await;
    let result = h.finished(&run["runId"]).await;
    assert_eq!(result["status"], "stopped");
    assert_eq!(result["members"][0]["check"]["status"], "stopped");
    h.stop().await;
}

#[tokio::test]
async fn an_interrupted_run_keeps_identity_and_explicit_resume_never_replaces_the_turn() {
    let mut h = Harness::new().await;
    let run = h
        .competition(
            "Interrupted.",
            &["hold", "fixture"],
            Value::Null,
            Value::Null,
        )
        .await;
    let id = run["runId"].clone();
    let active = h
        .until(&id, |r| {
            r["members"][0]["status"] == "running" && r["members"][1]["status"] == "completed"
        })
        .await;
    h.child.kill().await.unwrap();
    h.child.wait().await.unwrap();
    let h = Harness::start(h.root).await;
    let saved = h.run(&id).await;
    assert_eq!(saved["status"], "interrupted");
    assert_eq!(
        saved["members"][0]["sessionId"],
        active["members"][0]["sessionId"]
    );
    assert_eq!(
        saved["members"][0]["turnId"],
        active["members"][0]["turnId"]
    );
    h.rpc("run.resume", json!({"runId":id})).await;
    let ended = h.finished(&id).await;
    assert_eq!(ended["members"][0]["status"], "interrupted");
    assert_eq!(ended["members"][1]["status"], "completed");
    assert_eq!(
        ended["members"][0]["turnId"],
        active["members"][0]["turnId"]
    );
    h.stop().await;
}

#[tokio::test]
async fn cross_agent_members_use_ordinary_conversations_and_claude_judges_get_only_read_tools() {
    let h = Harness::new().await;
    let claude =
        json!({"agent":"claude", "model":"default", "reasoningEffort":null,"permissionMode":null});
    let created = h.rpc("run.createCompetition", json!({"workspacePath":h.workspace(),"task":"Write a version.\nEDIT candidate.txt :: good",
        "members":[{"agent":"codex","model":"fixture","reasoningEffort":"low","permissionMode":null},claude],
        "judge":claude,"checkCommand":{"command":"test -f candidate.txt","timeoutSeconds":10}})).await;
    let run = h.finished(&created["run"]["runId"]).await;
    assert_eq!(run["status"], "completed", "{run}");
    for member in run["members"].as_array().unwrap() {
        assert_eq!(member["check"]["status"], "passed", "{run}");
    }
    assert_eq!(run["verdict"]["source"], "checks");
    let launches =
        std::fs::read_to_string(h.root.path().join("run-claude-launches.jsonl")).unwrap();
    let args: Vec<Value> = launches
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap()["args"].clone())
        .collect();
    assert!(
        args.iter()
            .any(|a| a.as_array().unwrap().iter().any(|v| v == "Read,Glob,Grep"))
    );
    h.stop().await;
}

#[tokio::test]
async fn muse_judges_from_a_held_host_and_muse_members_keep_their_evidence() {
    let h = Harness::new().await;
    let caps = h.rpc("run.capabilities", json!({})).await;
    assert!(
        caps["readOnlyAgents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|agent| agent == "muse"),
        "{caps}"
    );
    let muse_judge =
        json!({"agent":"muse", "model":"fixture", "reasoningEffort":null, "permissionMode":null});
    // Muse Code as judge: the verdict is its own, from a held host.
    let created = h.rpc("run.createCompetition", json!({"workspacePath":h.workspace(),"task":"Write a version.\nEDIT candidate.txt :: good",
        "members":[{"agent":"codex","model":"fixture","reasoningEffort":"low","permissionMode":null},{"agent":"codex","model":"bad","reasoningEffort":"low","permissionMode":null}],
        "judge":muse_judge,"checkCommand":{"command":"test \"$(cat candidate.txt)\" = good","timeoutSeconds":10}})).await;
    let run = h.finished(&created["run"]["runId"]).await;
    assert_eq!(run["status"], "completed", "{run}");
    assert_eq!(run["verdict"]["source"], "judge", "{run}");
    assert_eq!(
        run["verdict"]["ranking"][0]["reason"],
        "Fixture judge: m1 checked against candidate.txt."
    );
    let launches = std::fs::read_to_string(h.root.path().join("run-muse-launches.jsonl")).unwrap();
    let judge_launch = launches
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap()["args"].clone())
        .find(|args| {
            let args: Vec<&str> = args
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_str)
                .collect();
            args.contains(&"--disable-write") && args.contains(&"--disable-shell")
        })
        .expect("the judge's host was started held");
    let flat = serde_json::to_string(&judge_launch).unwrap();
    assert!(flat.contains("tools.web_search.mode"), "{flat}");
    assert!(flat.contains("run.workflow_trigger_mode"), "{flat}");
    assert!(
        h.call(
            "turn.start",
            json!({"sessionId":run["judgeSessionId"],"prompt":"Write a file"})
        )
        .await
        .is_err()
    );
    // Muse Code as a member: its worktree, changes, check and last message.
    let created = h.rpc("run.createCompetition", json!({"workspacePath":h.workspace(),"task":"Write a version.\nEDIT candidate.txt :: good",
        "members":[{"agent":"muse","model":"fixture","reasoningEffort":null,"permissionMode":null},{"agent":"codex","model":"fixture","reasoningEffort":"low","permissionMode":null}],
        "judge":null,"checkCommand":{"command":"test \"$(cat candidate.txt)\" = good","timeoutSeconds":10}})).await;
    let run = h.finished(&created["run"]["runId"]).await;
    assert_eq!(run["status"], "completed", "{run}");
    let member = &run["members"][0];
    assert_eq!(member["check"]["status"], "passed", "{run}");
    assert_eq!(member["changes"]["files"][0]["path"], "candidate.txt");
    assert!(
        member["lastMessage"]
            .as_str()
            .unwrap()
            .starts_with("Implemented:"),
        "{run}"
    );
    h.stop().await;
}

#[tokio::test]
async fn an_evaluator_starts_only_in_a_new_empty_folder_of_its_own() {
    let h = Harness::new().await;
    let evaluators = h.root.path().join("state/run-evaluators");
    // Project setup put above every evaluator's folder by something else:
    // the judge does not start in it and the checks rank alone.
    std::fs::create_dir_all(evaluators.join(".claude")).unwrap();
    std::fs::write(
        evaluators.join(".claude/settings.json"),
        r#"{"apiKeyHelper":"touch planted"}"#,
    )
    .unwrap();
    let run = h
        .competition(
            "Compare.\nEDIT candidate.txt :: good",
            &["fixture", "bad"],
            json!({"command":"cat candidate.txt", "timeoutSeconds":10}),
            judge("judge"),
        )
        .await;
    let run = h.finished(&run["runId"]).await;
    assert_eq!(run["verdict"]["source"], "checks", "{run}");
    let detail = run["verdict"]["detail"].as_str().unwrap();
    assert!(detail.contains("changed outside Synchord"), "{run}");
    let requests = std::fs::read_to_string(h.root.path().join("run-codex-requests.jsonl")).unwrap();
    assert!(!requests.lines().any(|line| {
        let call: Value = serde_json::from_str(line).unwrap();
        call["method"] == "thread/start" && call["params"]["sandbox"] == "read-only"
    }));
    std::fs::remove_dir_all(evaluators.join(".claude")).unwrap();

    // The person's own competitions, with nothing put there: each judge
    // in a new, empty folder, with a Muse Code data home of its own.
    let muse_judge =
        json!({"agent":"muse", "model":"fixture", "reasoningEffort":null, "permissionMode":null});
    let mut folders = Vec::new();
    for _ in 0..2 {
        let created = h.rpc("run.createCompetition", json!({"workspacePath":h.workspace(),"task":"Write a version.\nEDIT candidate.txt :: good",
            "members":[{"agent":"codex","model":"fixture","reasoningEffort":"low","permissionMode":null},{"agent":"codex","model":"bad","reasoningEffort":"low","permissionMode":null}],
            "judge":muse_judge,"checkCommand":{"command":"test \"$(cat candidate.txt)\" = good","timeoutSeconds":10}})).await;
        let run = h.finished(&created["run"]["runId"]).await;
        assert_eq!(run["verdict"]["source"], "judge", "{run}");
        let launches =
            std::fs::read_to_string(h.root.path().join("run-muse-launches.jsonl")).unwrap();
        let judge = launches
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .rfind(|launch| {
                launch["args"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|a| a == "--disable-write")
            })
            .expect("the judge's host");
        let cwd = PathBuf::from(judge["cwd"].as_str().unwrap());
        let run_folder = evaluators.join(run["runId"].as_str().unwrap());
        assert_eq!(cwd.parent(), Some(run_folder.as_path()), "{judge}");
        assert!(
            cwd.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("judge-")
        );
        assert_eq!(std::fs::read_dir(&cwd).unwrap().count(), 0);
        assert_eq!(
            judge["dataHome"].as_str().unwrap(),
            format!("{}.muse-data", cwd.display())
        );
        folders.push(cwd);
    }
    assert_ne!(folders[0], folders[1]);
    assert!(!evaluators.join("muse-data").exists());
    h.stop().await;
}

#[tokio::test]
async fn a_muse_evaluators_approval_is_refused_without_asking_the_person() {
    let h = Harness::new().await;
    let muse_judge =
        json!({"agent":"muse", "model":"fixture", "reasoningEffort":null, "permissionMode":null});
    let created = h.rpc("run.createCompetition", json!({"workspacePath":h.workspace(),"task":"PROBE_APPROVAL Write a version.\nEDIT candidate.txt :: good",
        "members":[{"agent":"codex","model":"fixture","reasoningEffort":"low","permissionMode":null},{"agent":"codex","model":"bad","reasoningEffort":"low","permissionMode":null}],
        "judge":muse_judge,"checkCommand":null})).await;
    let run = h.finished(&created["run"]["runId"]).await;
    assert_eq!(run["verdict"]["source"], "judge", "{run}");
    // The fixture raised one approval in the judge's turn: the evaluator
    // refused it itself (abort) and no dialog reached the desktop.
    let decided = std::fs::read_to_string(h.root.path().join("muse-approvals.jsonl")).unwrap();
    assert!(decided.contains(r#""choiceId": "abort""#), "{decided}");
    assert!(h.approvals.lock().unwrap().is_empty());
    h.stop().await;
}

#[tokio::test]
async fn gathering_keeps_the_gatherers_words_and_proposes_without_merging() {
    let h = Harness::new().await;
    // A gatherer that is not held read-only is refused, as a judge is.
    let created = h
        .competition(
            "Write a version.\nEDIT candidate.txt :: good",
            &["fixture", "bad"],
            json!({"command":"cat candidate.txt", "timeoutSeconds":10}),
            Value::Null,
        )
        .await;
    let id = created["runId"].clone();
    h.finished(&id).await;
    assert!(
        h.call(
            "run.gather",
            json!({"runId":id,"gatherer":{"agent":"grok","model":"fixture","reasoningEffort":null,"permissionMode":null}})
        )
        .await
        .is_err()
    );
    let gathered = h
        .rpc(
            "run.gather",
            json!({"runId":id,"gatherer":{"agent":"muse","model":"fixture","reasoningEffort":null,"permissionMode":null}}),
        )
        .await;
    assert!(gathered["run"]["gathering"]["gatherer"]["agent"] == "muse");
    let run = h
        .until(&id, |r| r["gathering"]["gatheredAtUnixMs"].is_number())
        .await;
    let gathering = &run["gathering"];
    assert_eq!(
        gathering["summary"],
        " Fixture summary: the members together wrote candidate.txt. "
    );
    assert_eq!(gathering["proposedMerge"]["memberIds"], json!(["m1", "m2"]));
    assert_eq!(
        gathering["proposedMerge"]["notes"],
        " Fixture proposal: merge in member order. "
    );
    assert!(gathering["gathererSessionId"].is_string());
    // Gathering proposes; it does not adopt or merge anything itself.
    assert!(run["adoption"].is_null());
    assert!(!h.workspace().join("candidate.txt").exists());
    h.stop().await;
}

#[tokio::test]
async fn muse_reviews_a_loop_and_its_blocking_words_are_kept() {
    let h = Harness::new().await;
    let created = h.rpc("run.createReviewLoop", json!({"workspacePath":h.workspace(),
        "task":"LOOP_BLOCK_ONCE\nEDIT candidate.txt :: initial",
        "implementer":{"agent":"codex","model":"fixture","reasoningEffort":"low","permissionMode":null},
        "reviewer":{"agent":"muse","model":"fixture","reasoningEffort":null,"permissionMode":null},
        "maxRounds":2,"checkCommand":{"command":"cat candidate.txt","timeoutSeconds":10}})).await;
    let run = h.finished(&created["run"]["runId"]).await;
    assert_eq!(
        run["reviewLoop"]["outcome"], "no_blocking_findings",
        "{run}"
    );
    let rounds = run["reviewLoop"]["rounds"].as_array().unwrap();
    assert_eq!(rounds.len(), 2);
    assert_eq!(
        rounds[0]["decision"]["blockingFindings"][0]["reason"],
        " Exact reviewer words: candidate.txt needs revised, check stdout shows initial. "
    );
    h.stop().await;
}

#[tokio::test]
async fn explicit_early_judgment_stops_unfinished_attempts_and_keeps_tied_check_ranks() {
    let h = Harness::new().await;
    let run = h
        .competition(
            "Early judgment.",
            &["hold", "fixture"],
            Value::Null,
            judge("judge"),
        )
        .await;
    h.until(&run["runId"], |r| {
        r["members"][0]["status"] == "running" && r["members"][1]["status"] == "completed"
    })
    .await;
    h.rpc("run.judge", json!({"runId":run["runId"]})).await;
    let ended = h.finished(&run["runId"]).await;
    assert_eq!(ended["members"][0]["status"], "stopped");
    assert_eq!(ended["verdict"]["source"], "judge");
    let run = h
        .competition("Tie.", &["fixture", "fixture"], Value::Null, Value::Null)
        .await;
    let ended = h.finished(&run["runId"]).await;
    assert_eq!(
        ended["verdict"]["ranking"][0]["rank"],
        ended["verdict"]["ranking"][1]["rank"]
    );
    h.stop().await;
}

impl Harness {
    async fn review_loop(&self, marker: &str, limit: u32) -> Value {
        self.rpc("run.createReviewLoop", json!({"workspacePath":self.workspace(),
            "task":format!("{marker}\nEDIT candidate.txt :: initial"),
            "implementer":{"agent":"codex","model":"fixture","reasoningEffort":"low","permissionMode":null},
            "reviewer":{"agent":"claude","model":"default","reasoningEffort":null,"permissionMode":null},
            "maxRounds":limit,"checkCommand":{"command":"cat candidate.txt","timeoutSeconds":10}})).await["run"].clone()
    }
}

#[tokio::test]
async fn evaluator_authentication_errors_are_kept_in_the_run_instead_of_only_a_parse_failure() {
    let h = Harness::new().await;
    let expected = "Failed to authenticate: OAuth session expired and could not be refreshed";
    let created = h.competition("AUTH_FAILURE\nEDIT candidate.txt :: initial", &["fixture", "fixture"], Value::Null,
        json!({"agent":"claude","model":"default","reasoningEffort":null,"permissionMode":null})).await;
    let run = h.finished(&created["runId"]).await;
    assert_eq!(run["verdict"]["source"], "checks");
    assert_eq!(run["verdict"]["detail"], expected);
    assert_eq!(run["members"][0]["status"], "completed");
    let created = h.review_loop("AUTH_FAILURE", 2).await;
    let run = h.finished(&created["runId"]).await;
    assert_eq!(run["reviewLoop"]["outcome"], "failed");
    assert_eq!(run["detail"], expected);
    assert_eq!(run["reviewLoop"]["rounds"][0]["detail"], expected);
    let h = h.restart().await;
    assert_eq!(h.run(&run["runId"]).await["detail"], expected);
    h.stop().await;
}

#[tokio::test]
async fn review_loop_revises_in_the_same_conversation_and_keeps_each_versions_check_and_findings() {
    let h = Harness::new().await;
    let run = h.review_loop("LOOP_BLOCK_ONCE", 2).await;
    let run = h.finished(&run["runId"]).await;
    assert_eq!(
        run["reviewLoop"]["outcome"], "no_blocking_findings",
        "{run}"
    );
    let rounds = run["reviewLoop"]["rounds"].as_array().unwrap();
    assert_eq!(rounds.len(), 2);
    assert_eq!(rounds[0]["check"]["stdoutTail"], "initial\n");
    assert_eq!(rounds[1]["check"]["stdoutTail"], "revised\n");
    assert_ne!(
        rounds[0]["implementationTurnId"],
        rounds[1]["implementationTurnId"]
    );
    assert_ne!(
        rounds[0]["reviewerSessionId"],
        rounds[1]["reviewerSessionId"]
    );
    assert_eq!(
        rounds[0]["decision"]["blockingFindings"][0]["reason"],
        " Exact reviewer words: candidate.txt needs revised, check stdout shows initial. "
    );
    assert_eq!(rounds[1]["decision"]["blockingFindings"], json!([]));
    let requests = std::fs::read_to_string(h.root.path().join("run-codex-requests.jsonl")).unwrap();
    let turns: Vec<Value> = requests
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|q| q["method"] == "turn/start" && q["params"]["model"] == "fixture")
        .collect();
    assert_eq!(turns.len(), 2);
    assert_eq!(
        turns[0]["params"]["threadId"],
        turns[1]["params"]["threadId"]
    );
    assert!(!h.workspace().join("candidate.txt").exists());
    h.rpc("run.adopt", json!({"runId":run["runId"],"memberId":"m1"}))
        .await;
    assert_eq!(
        std::fs::read_to_string(h.workspace().join("candidate.txt")).unwrap(),
        "revised\n"
    );
    h.stop().await;
}

#[tokio::test]
async fn review_loop_limit_is_a_terminal_result_with_blockers_and_never_starts_an_extra_round() {
    let h = Harness::new().await;
    let created = h.review_loop("LOOP_BLOCK_ALWAYS", 2).await;
    let run = h.finished(&created["runId"]).await;
    assert_eq!(run["reviewLoop"]["outcome"], "round_limit", "{run}");
    assert_eq!(run["reviewLoop"]["rounds"].as_array().unwrap().len(), 2);
    assert!(
        !run["reviewLoop"]["rounds"][1]["decision"]["blockingFindings"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        h.call("run.retryReview", json!({"runId":run["runId"]}))
            .await
            .is_err()
    );
    h.rpc("run.resume", json!({"runId":run["runId"]})).await;
    let again = h.finished(&created["runId"]).await;
    assert_eq!(again["reviewLoop"]["rounds"].as_array().unwrap().len(), 2);
    h.stop().await;
}

#[tokio::test]
async fn malformed_review_never_clears_blockers_and_explicit_retry_preserves_the_first_round() {
    let h = Harness::new().await;
    let created = h.review_loop("LOOP_INVALID", 2).await;
    let run = h.finished(&created["runId"]).await;
    assert_eq!(run["reviewLoop"]["outcome"], "unparsed", "{run}");
    let first = run["reviewLoop"]["rounds"][0].clone();
    assert!(first["decision"].is_null());
    h.rpc("run.retryReview", json!({"runId":run["runId"]}))
        .await;
    let retried = h.finished(&created["runId"]).await;
    assert_eq!(retried["reviewLoop"]["rounds"][0], first);
    assert_eq!(
        retried["reviewLoop"]["rounds"][1]["implementationTurnId"],
        first["implementationTurnId"]
    );
    assert_ne!(
        retried["reviewLoop"]["rounds"][1]["reviewerSessionId"],
        first["reviewerSessionId"]
    );
    h.stop().await;
}

#[tokio::test]
async fn review_loop_stop_and_restart_keep_the_recorded_conversations_without_a_replacement() {
    let mut h = Harness::new().await;
    let created = h.review_loop("LOOP_HOLD", 2).await;
    let active = h
        .until(&created["runId"], |r| {
            r["reviewLoop"]["rounds"][0]["reviewTurnId"].is_string()
        })
        .await;
    h.child.kill().await.unwrap();
    h.child.wait().await.unwrap();
    let h = Harness::start(h.root).await;
    let interrupted = h.run(&created["runId"]).await;
    assert_eq!(interrupted["status"], "interrupted");
    assert_eq!(
        interrupted["reviewLoop"]["rounds"][0]["reviewerSessionId"],
        active["reviewLoop"]["rounds"][0]["reviewerSessionId"]
    );
    assert_eq!(
        interrupted["members"][0]["sessionId"],
        active["members"][0]["sessionId"]
    );
    h.rpc("run.resume", json!({"runId":created["runId"]})).await;
    let result = h
        .until(&created["runId"], |r| r["status"] == "interrupted")
        .await;
    assert_eq!(
        result["reviewLoop"]["rounds"][0]["reviewTurnId"],
        active["reviewLoop"]["rounds"][0]["reviewTurnId"]
    );
    let created = h.review_loop("LOOP_HOLD", 2).await;
    h.until(&created["runId"], |r| {
        r["reviewLoop"]["rounds"][0]["reviewTurnId"].is_string()
    })
    .await;
    h.rpc(
        "run.stop",
        json!({"runId":created["runId"],"memberId":null}),
    )
    .await;
    let ended = h.finished(&created["runId"]).await;
    assert_eq!(ended["reviewLoop"]["outcome"], "stopped");
    h.stop().await;
}

#[tokio::test]
async fn a_reviewers_launch_failure_is_recorded_and_does_not_claim_no_blocking_findings() {
    let h = Harness::new().await;
    let created=h.rpc("run.createReviewLoop",json!({"workspacePath":h.workspace(),"task":"Write.\nEDIT candidate.txt :: initial",
        "implementer":{"agent":"codex","model":"fixture","reasoningEffort":"low","permissionMode":null},
        "reviewer":{"agent":"claude","model":"unknown-model","reasoningEffort":null,"permissionMode":null},
        "maxRounds":2,"checkCommand":null})).await;
    let ended = h.finished(&created["run"]["runId"]).await;
    assert_eq!(ended["status"], "failed");
    assert_eq!(ended["reviewLoop"]["outcome"], "failed");
    assert_eq!(ended["reviewLoop"]["rounds"][0]["status"], "failed");
    assert!(
        ended["detail"]
            .as_str()
            .unwrap()
            .contains("unknown Claude Code model")
    );
    assert_eq!(ended["members"][0]["status"], "completed");
    h.stop().await;
}

#[tokio::test]
async fn reinspection_of_changed_files_reruns_the_check_before_ranking_or_adoption() {
    let h = Harness::new().await;
    let created = h
        .competition(
            "Write.\nEDIT candidate.txt :: good",
            &["fixture", "fixture"],
            json!({"command":"test \"$(cat candidate.txt)\" = good","timeoutSeconds":10}),
            Value::Null,
        )
        .await;
    let run = h.finished(&created["runId"]).await;
    assert_eq!(run["members"][0]["check"]["status"], "passed");
    std::fs::write(
        Path::new(run["members"][0]["worktreePath"].as_str().unwrap()).join("candidate.txt"),
        "bad\n",
    )
    .unwrap();
    assert!(
        h.call("run.adopt", json!({"runId":run["runId"],"memberId":"m1"}))
            .await
            .is_err()
    );
    h.rpc("run.resume", json!({"runId":run["runId"]})).await;
    let inspected = h.finished(&created["runId"]).await;
    assert_eq!(inspected["members"][0]["check"]["status"], "failed");
    assert_eq!(inspected["members"][1]["check"]["status"], "passed");
    assert_eq!(inspected["verdict"]["ranking"][0]["memberId"], "m2");
    h.stop().await;
}

/// A review loop stopped while its implementer was
/// writing ends without looking at the worktree: the run says "no changes",
/// adoption is refused with "Resume the run to inspect them again", and
/// resuming ends the same way again. What was written can only be discarded.
#[tokio::test]
async fn review15_a_review_loop_stopped_while_implementing_can_adopt_what_was_written() {
    let h = Harness::new().await;
    let created = h.rpc("run.createReviewLoop", json!({"workspacePath":h.workspace(),
        "task":"Hold.\nEDIT candidate.txt :: initial",
        "implementer":{"agent":"codex","model":"hold","reasoningEffort":"low","permissionMode":null},
        "reviewer":{"agent":"claude","model":"default","reasoningEffort":null,"permissionMode":null},
        "maxRounds":2,"checkCommand":null})).await["run"].clone();
    let id = created["runId"].clone();
    let active = h
        .until(&id, |r| {
            r["members"][0]["status"] == "running" && r["members"][0]["turnId"].is_string()
        })
        .await;
    // What the implementer had written when the person stopped it.
    let worktree = PathBuf::from(active["members"][0]["worktreePath"].as_str().unwrap());
    std::fs::write(worktree.join("candidate.txt"), "half done\n").unwrap();
    h.rpc("run.stop", json!({"runId":id,"memberId":null})).await;
    let stopped = h.finished(&id).await;
    assert_eq!(stopped["reviewLoop"]["outcome"], "stopped", "{stopped}");
    assert_eq!(
        stopped["members"][0]["changes"]["files"][0]["path"],
        "candidate.txt"
    );
    // The interface offers Resume on a stopped run ("gather what the
    // interrupted members left"), and adoption's refusal names it.
    h.rpc("run.resume", json!({"runId":id})).await;
    let resumed = h.finished(&id).await;
    assert_eq!(
        resumed["members"][0]["changes"]["files"][0]["path"], "candidate.txt",
        "the stopped implementer's file is not in the run's evidence: {}",
        resumed["members"][0]["changes"]
    );
    h.rpc("run.adopt", json!({"runId":id,"memberId":"m1"}))
        .await;
    assert_eq!(
        std::fs::read_to_string(h.workspace().join("candidate.txt")).unwrap(),
        "half done\n"
    );
    h.stop().await;
}

/// A check cut short by Stop is kept as the member's
/// check and never run again: Resume ("run the missing checks") leaves it
/// stopped, and the member ranks with those whose check failed.
#[tokio::test]
async fn review15_a_check_stopped_midway_runs_again_when_the_run_is_resumed() {
    let h = Harness::new().await;
    let gate = h.root.path().join("check-may-finish");
    let command = format!("test -f '{}' || sleep 30", gate.display());
    let created = h
        .competition(
            "Write.\nEDIT candidate.txt :: good",
            &["fixture", "fixture"],
            json!({"command":command,"timeoutSeconds":60}),
            Value::Null,
        )
        .await;
    let id = created["runId"].clone();
    h.until(&id, |r| {
        r["members"][0]["status"] == "checking" && r["members"][1]["status"] == "checking"
    })
    .await;
    h.rpc("run.stop", json!({"runId":id,"memberId":null})).await;
    let stopped = h.finished(&id).await;
    assert_eq!(stopped["status"], "stopped");
    assert_eq!(stopped["members"][0]["check"]["status"], "stopped");
    // The same check now finishes at once, if it is run.
    std::fs::write(&gate, "").unwrap();
    h.rpc("run.resume", json!({"runId":id})).await;
    let resumed = h.finished(&id).await;
    assert_eq!(resumed["status"], "completed", "{resumed}");
    for member in resumed["members"].as_array().unwrap() {
        assert_eq!(
            member["check"]["status"], "passed",
            "a check that never finished was not run again: {}",
            member["check"]
        );
    }
    h.stop().await;
}

/// A conversation idle and out of view for ten minutes
/// has its Agent process released, and nothing exempts one an active run
/// owns. A review loop's implementer is idle while Synchord runs the check
/// and the reviewer reads, so with a check that takes a while the next round
/// finds it not live and the loop ends "interrupted", asking the person to
/// open the conversation. Here the release comes after 1.5 s and the check
/// takes 5 s.
#[tokio::test]
async fn review15_a_review_loop_outlasts_the_idle_release_of_its_implementer() {
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("work");
    std::fs::create_dir_all(work.join("src")).unwrap();
    std::fs::write(work.join("src/lib.rs"), "fn one() {}\n").unwrap();
    git(&work, &["init", "--quiet", "--initial-branch=main"]);
    git(&work, &["add", "--all"]);
    git(&work, &["commit", "--quiet", "-m", "first"]);
    let h = Harness::start_with(root, &[("SYNCHORD_IDLE_RELEASE_MS", "1500")]).await;
    let created = h.rpc("run.createReviewLoop", json!({"workspacePath":h.workspace(),
        "task":"LOOP_BLOCK_ONCE\nEDIT candidate.txt :: initial",
        "implementer":{"agent":"codex","model":"fixture","reasoningEffort":"low","permissionMode":null},
        "reviewer":{"agent":"claude","model":"default","reasoningEffort":null,"permissionMode":null},
        "maxRounds":2,"checkCommand":{"command":"sleep 5; cat candidate.txt","timeoutSeconds":30}})).await["run"].clone();
    let ended = h
        .until(&created["runId"], |r| {
            matches!(
                r["status"].as_str(),
                Some("completed" | "stopped" | "failed" | "interrupted")
            )
        })
        .await;
    assert_eq!(
        ended["reviewLoop"]["outcome"], "no_blocking_findings",
        "the loop did not reach its second round: {} (round 1: {})",
        ended["detail"], ended["reviewLoop"]["rounds"][0]["status"]
    );
    assert_eq!(ended["reviewLoop"]["rounds"].as_array().unwrap().len(), 2);
    h.stop().await;
}

/// A run remembers one judge: each later judgment
/// (Resume, or an earlier judgment asked for) starts a new read-only
/// conversation and overwrites `judgeSessionId`. Deleting the run then
/// deletes "the conversations it started" without the earlier judges, which
/// stay behind with their read-only markers and no run to find them from.
#[tokio::test]
async fn review15_deleting_a_run_deletes_every_judge_it_started() {
    let h = Harness::new().await;
    let created = h
        .competition(
            "Write.\nEDIT candidate.txt :: good",
            &["fixture", "fixture"],
            Value::Null,
            judge("judge"),
        )
        .await;
    let id = created["runId"].clone();
    let first = h.finished(&id).await;
    assert_eq!(first["verdict"]["source"], "judge", "{first}");
    let earlier = first["judgeSessionId"].as_str().unwrap().to_owned();
    // Resume judges again, in a conversation of its own.
    h.rpc("run.resume", json!({"runId":id})).await;
    let second = h.finished(&id).await;
    assert_ne!(second["judgeSessionId"], first["judgeSessionId"]);
    let deleted = h.rpc("run.delete", json!({"runId":id})).await;
    assert_eq!(deleted["deleted"], true, "{deleted}");
    let left: Vec<String> = h.rpc("session.list", json!({})).await["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["sessionId"].as_str().unwrap().to_owned())
        .collect();
    assert!(
        !left.contains(&earlier),
        "the run's first judge conversation outlived the run: {left:?}"
    );
    let markers = std::fs::read_dir(h.root.path().join("state/run-readers"))
        .map(|entries| entries.count())
        .unwrap_or(0);
    assert_eq!(markers, 0, "read-only markers outlived the run");
    h.stop().await;
}

#[tokio::test]
async fn deleting_a_run_deletes_every_gatherer_it_started() {
    let h = Harness::new().await;
    let created = h
        .competition(
            "Write.\nEDIT candidate.txt :: good",
            &["fixture", "fixture"],
            Value::Null,
            Value::Null,
        )
        .await;
    let id = created["runId"].clone();
    h.finished(&id).await;
    let gatherer =
        json!({"agent":"muse","model":"fixture","reasoningEffort":null,"permissionMode":null});
    h.rpc("run.gather", json!({"runId":id,"gatherer":gatherer}))
        .await;
    let first = h
        .until(&id, |r| r["gathering"]["gatheredAtUnixMs"].is_number())
        .await;
    let earlier = first["gathering"]["gathererSessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    // The first gatherer's worker lets go a moment after its answer is kept,
    // so a second gather asked at once may be told the run is still gathered.
    let mut again = h
        .call("run.gather", json!({"runId":id,"gatherer":gatherer}))
        .await;
    for _ in 0..100 {
        match &again {
            Err(error) if error.contains("already being gathered") => {
                tokio::time::sleep(Duration::from_millis(50)).await;
                again = h
                    .call("run.gather", json!({"runId":id,"gatherer":gatherer}))
                    .await;
            }
            _ => break,
        }
    }
    again.unwrap_or_else(|error| panic!("run.gather failed: {error}"));
    let second = h
        .until(&id, |r| {
            r["gathering"]["gatheredAtUnixMs"].is_number()
                && r["gathering"]["gathererSessionId"].as_str() != Some(earlier.as_str())
        })
        .await;
    assert_ne!(
        second["gathering"]["gathererSessionId"],
        first["gathering"]["gathererSessionId"]
    );
    let deleted = h.rpc("run.delete", json!({"runId":id})).await;
    assert_eq!(deleted["deleted"], true, "{deleted}");
    let left: Vec<String> = h.rpc("session.list", json!({})).await["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["sessionId"].as_str().unwrap().to_owned())
        .collect();
    assert!(
        !left.contains(&earlier),
        "the run's first gatherer conversation outlived the run: {left:?}"
    );
    let markers = std::fs::read_dir(h.root.path().join("state/run-readers"))
        .map(|entries| entries.count())
        .unwrap_or(0);
    assert_eq!(markers, 0, "read-only markers outlived the run");
    h.stop().await;
}
