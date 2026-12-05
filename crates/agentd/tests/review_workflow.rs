//! Cross-Agent review (stage 5) through the production service and stand-in
//! CLIs: one conversation's work, in a Git workspace, is reviewed in a
//! conversation on another Agent. No vendor login, model or account is
//! involved.
#![cfg(unix)]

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
        let claude = install(
            root.path(),
            "claude",
            include_str!("fixtures/review-claude.py"),
        );
        let codex = install(
            root.path(),
            "codex",
            include_str!("fixtures/review-codex.py"),
        );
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
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, mut inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        let changes = Arc::new(Mutex::new(Vec::new()));
        let (recorded, answers) = (changes.clone(), client.clone());
        tokio::spawn(async move {
            while let Some(inbound) = inbox.recv().await {
                match inbound {
                    RpcInbound::Notification(notification)
                        if notification.method == "review.changed" =>
                    {
                        recorded
                            .lock()
                            .unwrap()
                            .push(notification.params["review"].clone());
                    }
                    RpcInbound::Request(request) => {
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
        self.call(method, params)
            .await
            .unwrap_or_else(|error| panic!("{method} failed: {error}"))
    }

    async fn create(&self, agent: &str, title: &str) -> Value {
        let transport = match agent {
            "grok" => "acp",
            "muse" => "msp",
            "antigravity" => "antigravity_server",
            _ => "native",
        };
        let session = self
            .rpc(
                "session.create",
                json!({"workspacePath": self.workspace(), "agent": agent, "transport": transport}),
            )
            .await["snapshot"]["sessionId"]
            .clone();
        self.rpc(
            "session.update",
            json!({"sessionId": session, "title": title}),
        )
        .await;
        session
    }

    async fn events(&self, session: &Value) -> Vec<Value> {
        self.rpc(
            "session.events",
            json!({"sessionId": session, "afterSeq": 0}),
        )
        .await["events"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    /// Start a turn and wait for it to end.
    async fn turn(&self, session: &Value, prompt: &str) -> Value {
        let turn = self
            .rpc(
                "turn.start",
                json!({"sessionId": session, "prompt": prompt}),
            )
            .await["turnId"]
            .clone();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(event) =
                self.events(session).await.into_iter().find(|event| {
                    event["turnId"] == turn && event["event"]["type"] == "turn_completed"
                })
            {
                assert_eq!(event["event"]["status"], "completed", "{event}");
                return turn;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "turn {turn} never completed"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn reviews(&self, session: Option<&Value>) -> Vec<Value> {
        let params = session.map_or_else(|| json!({}), |session| json!({"sessionId": session}));
        self.rpc("review.list", params).await["reviews"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    /// The review once `ready` holds, or a panic naming what it was instead.
    async fn review_when(&self, review: &Value, ready: impl Fn(&Value) -> bool) -> Value {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            let current = self
                .reviews(None)
                .await
                .into_iter()
                .find(|entry| entry["reviewId"] == *review);
            if let Some(current) = current
                && ready(&current)
            {
                return current;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "review never ready: {:?}",
                self.reviews(None).await
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    fn statuses_notified(&self, review: &Value) -> Vec<String> {
        self.changes
            .lock()
            .unwrap()
            .iter()
            .filter(|change| change["reviewId"] == *review)
            .map(|change| {
                change["rounds"]
                    .as_array()
                    .and_then(|rounds| rounds.last())
                    .map(|round| round["status"].as_str().unwrap_or_default().to_owned())
                    .unwrap_or_default()
            })
            .collect()
    }
}

fn round_status(review: &Value) -> &str {
    review["rounds"]
        .as_array()
        .and_then(|rounds| rounds.last())
        .and_then(|round| round["status"].as_str())
        .unwrap_or_default()
}

const IMPLEMENT: &str = "Add two().\nEDIT src/lib.rs :: fn one() {}\\nfn two() {}\nRUN cargo test => 0 :: test result: ok. 3 passed\nRUN npx vitest run => 1 :: 1 test failed: two.test.ts\nRUN cat src/lib.rs => 0 :: fn one";

/// A Codex conversation's work is reviewed in a new Claude Code conversation:
/// the reviewer is told the user's brief first, then the revision, the diff,
/// the checks and what the implementer was asked and answered; the two
/// conversations know each other from either side; and the reviewer's reply
/// is the round's findings.
#[tokio::test]
async fn a_new_claude_code_conversation_reviews_a_codex_conversations_work() {
    let h = Harness::new().await;
    let implementer = h.create("codex", "Parser work").await;
    h.turn(&implementer, IMPLEMENT).await;
    // The stand-in wrote the file: the change is uncommitted work.
    assert_eq!(
        std::fs::read_to_string(h.workspace().join("src/lib.rs")).unwrap(),
        "fn one() {}\\nfn two() {}\n"
    );
    let head = git(&h.workspace(), &["rev-parse", "HEAD"]);

    let prepared = h
        .rpc("review.prepare", json!({"sessionId": implementer}))
        .await;
    let evidence = &prepared["evidence"];
    assert_eq!(evidence["revision"]["repository"], true, "{prepared}");
    assert_eq!(evidence["revision"]["branch"], "main");
    assert_eq!(evidence["revision"]["head"], head.as_str());
    assert_eq!(evidence["base"], head.as_str());
    assert_eq!(
        evidence["files"],
        json!([{"path": "src/lib.rs", "status": "M", "added": 1, "removed": 1}])
    );
    // The latest run of each check, and how it ended; reading is not one.
    assert_eq!(
        evidence["checks"],
        json!([
            {"command": "cargo test", "outcome": "passed", "exitCode": 0},
            {"command": "npx vitest run", "outcome": "failed", "exitCode": 1}
        ])
    );
    assert_eq!(evidence["turns"], 1);
    let tree = evidence["revision"]["workspaceTree"]
        .as_str()
        .unwrap()
        .to_owned();
    let text = prepared["evidenceText"].as_str().unwrap();
    assert!(
        text.starts_with("---\nSynchord review request · round 1\n"),
        "{text}"
    );
    // Preparing sent nothing and changed nothing.
    assert!(h.reviews(None).await.is_empty());
    assert_eq!(
        git(&h.workspace(), &["status", "--porcelain"]),
        "M src/lib.rs"
    );

    let brief = "Check two() for off-by-one errors.";
    let requested = h
        .rpc(
            "review.request",
            json!({
                "sessionId": implementer,
                "reviewer": {"type": "new", "agent": "claude"},
                "brief": brief,
                "expectedWorkspaceTree": tree,
            }),
        )
        .await["review"]
        .clone();
    let review = requested["reviewId"].clone();
    let reviewer = requested["reviewerSessionId"].clone();
    assert_eq!(requested["implementerSessionId"], implementer);
    assert_eq!(requested["implementerAgent"], "codex");
    assert_eq!(requested["reviewerAgent"], "claude");
    assert_eq!(requested["rounds"][0]["brief"], brief);
    assert_eq!(requested["rounds"][0]["evidence"], *evidence);

    let finished = h
        .review_when(&review, |review| round_status(review) == "findings_ready")
        .await;
    let round = &finished["rounds"][0];
    assert!(round["requestTurnId"].is_string(), "{finished}");
    assert!(round["finishedAtUnixMs"].is_number(), "{finished}");
    let findings = h.rpc("review.findings", json!({"reviewId": review})).await;
    assert_eq!(findings["round"], 1);
    // The reviewer read the brief first and the revision it was given.
    assert_eq!(
        findings["findings"],
        format!("Findings (round 1): {brief}. Reviewed tree {tree}.")
    );

    // What the reviewer's conversation shows is what it was sent: the brief,
    // then Synchord's evidence.
    let started = h
        .events(&reviewer)
        .await
        .into_iter()
        .find(|event| event["event"]["type"] == "turn_started")
        .unwrap();
    let sent = started["event"]["prompt"].as_str().unwrap();
    assert!(
        sent.starts_with(&format!(
            "{brief}\n\n---\nSynchord review request · round 1\n"
        )),
        "{sent}"
    );
    assert!(
        sent.contains("Codex's conversation \"Parser work\""),
        "{sent}"
    );
    assert!(
        sent.contains(&format!("branch main at commit {head}")),
        "{sent}"
    );
    assert!(sent.contains("  M src/lib.rs +1 -1"), "{sent}");
    assert!(sent.contains("+fn one() {}\\nfn two() {}"), "{sent}");
    assert!(sent.contains("  passed  `cargo test` (exit 0)"), "{sent}");
    assert!(
        sent.contains("  FAILED  `npx vitest run` (exit 1)"),
        "{sent}"
    );
    assert!(sent.contains("1 test failed: two.test.ts"), "{sent}");
    assert!(sent.contains("1 other command"), "{sent}");
    assert!(sent.contains("> User: Add two()."), "{sent}");

    // An ordinary conversation, in the implementer's workspace, titled for
    // the work it reviews; both sides find the review.
    let state = h.rpc("state.snapshot", json!({})).await;
    let stored = state["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|session| session["sessionId"] == reviewer)
        .unwrap()
        .clone();
    assert_eq!(stored["agent"], "claude");
    assert_eq!(stored["title"], "Review: Parser work");
    assert_eq!(stored["workspacePath"], json!(h.workspace()));
    for side in [&implementer, &reviewer] {
        let listed = h.reviews(Some(side)).await;
        assert_eq!(listed.len(), 1, "{listed:?}");
        assert_eq!(listed[0]["reviewId"], review);
    }
    let statuses = h.statuses_notified(&review);
    assert_eq!(
        statuses.first().map(String::as_str),
        Some("requested"),
        "{statuses:?}"
    );
    assert!(statuses.contains(&"reviewing".to_owned()), "{statuses:?}");
    assert_eq!(
        statuses.last().map(String::as_str),
        Some("findings_ready"),
        "{statuses:?}"
    );

    // Both conversations and the relationship survive the service.
    let h = h.restart().await;
    let reopened = h.reviews(Some(&implementer)).await;
    assert_eq!(reopened.len(), 1);
    assert_eq!(reopened[0], finished);
    assert_eq!(
        h.rpc("review.findings", json!({"reviewId": review})).await,
        findings
    );
    h.stop().await;
}

/// A conversation cannot review itself, a request must use the evidence the
/// user saw, and an existing reviewer must be open. Each refusal leaves the
/// review list empty.
#[tokio::test]
async fn a_request_that_cannot_be_what_was_shown_is_refused() {
    let h = Harness::new().await;
    let implementer = h.create("codex", "Work").await;
    h.turn(
        &implementer,
        "Change it.\nEDIT src/lib.rs :: fn changed() {}",
    )
    .await;
    let prepared = h
        .rpc("review.prepare", json!({"sessionId": implementer}))
        .await;
    let tree = prepared["evidence"]["revision"]["workspaceTree"].clone();
    let new = json!({"type": "new", "agent": "claude"});
    let itself = h
        .call(
            "review.request",
            json!({"sessionId": implementer, "reviewer": {"type": "existing", "sessionId": implementer}, "brief": "Look."}),
        )
        .await
        .unwrap_err();
    assert!(itself.contains("cannot review itself"), "{itself}");
    // The files changed after the evidence was shown.
    std::fs::write(h.workspace().join("src/lib.rs"), "fn later() {}\n").unwrap();
    let stale = h
        .call(
            "review.request",
            json!({"sessionId": implementer, "reviewer": new, "brief": "Look.", "expectedWorkspaceTree": tree}),
        )
        .await
        .unwrap_err();
    assert!(
        stale.contains("changed since its evidence was shown"),
        "{stale}"
    );
    // An existing conversation whose Agent is not running.
    let other = h.create("claude", "Other").await;
    h.rpc("session.close", json!({"sessionId": other})).await;
    let closed = h
        .call(
            "review.request",
            json!({"sessionId": implementer, "reviewer": {"type": "existing", "sessionId": other}, "brief": "Look."}),
        )
        .await
        .unwrap_err();
    assert!(closed.contains("open it first"), "{closed}");
    assert!(h.reviews(None).await.is_empty());
    // No reviewer was created for them.
    let state = h.rpc("state.snapshot", json!({})).await;
    assert_eq!(state["sessions"].as_array().unwrap().len(), 2);
    h.stop().await;
}

/// A Claude Code conversation's work is reviewed by a Codex conversation
/// that already exists; a round can be stopped while the reviewer works.
#[tokio::test]
async fn an_existing_codex_conversation_reviews_and_a_round_can_be_stopped() {
    let h = Harness::new().await;
    let implementer = h.create("claude", "Claude work").await;
    h.turn(
        &implementer,
        "Rename one().\nEDIT src/lib.rs :: fn uno() {}\nRUN cargo clippy => 0 :: ok\nRUN cargo test => 101 :: failed",
    )
    .await;
    let prepared = h
        .rpc("review.prepare", json!({"sessionId": implementer}))
        .await;
    // Claude Code gives no code for a success: finished, no failure reported.
    assert_eq!(
        prepared["evidence"]["checks"],
        json!([
            {"command": "cargo clippy", "outcome": "completed"},
            {"command": "cargo test", "outcome": "failed", "exitCode": 101}
        ])
    );
    let reviewer = h.create("codex", "Standing reviewer").await;
    let requested = h
        .rpc(
            "review.request",
            json!({
                "sessionId": implementer,
                "reviewer": {"type": "existing", "sessionId": reviewer},
                "brief": "Look closely. HOLD",
            }),
        )
        .await["review"]
        .clone();
    let review = requested["reviewId"].clone();
    assert_eq!(requested["reviewerSessionId"], reviewer);
    assert_eq!(requested["reviewerAgent"], "codex");
    h.review_when(&review, |review| round_status(review) == "reviewing")
        .await;
    // The work stands still while it is reviewed: the two conversations
    // share the workspace, so the implementer's next turn waits.
    let busy = h
        .call(
            "turn.start",
            json!({"sessionId": implementer, "prompt": "More work."}),
        )
        .await
        .unwrap_err();
    assert!(busy.contains("already running in this workspace"), "{busy}");

    let stopped = h.rpc("review.stop", json!({"reviewId": review})).await["review"].clone();
    assert_eq!(round_status(&stopped), "stopped", "{stopped}");
    // Its turn really stopped, and the record did not move after.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let ended = h.events(&reviewer).await.into_iter().any(|event| {
            event["event"]["type"] == "turn_completed"
                && event["turnId"] == stopped["rounds"][0]["requestTurnId"]
        });
        if ended {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the reviewer's turn never stopped"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(round_status(&h.reviews(None).await[0]), "stopped");
    h.stop().await;
}

impl Harness {
    /// Ask a new conversation on `agent` to review, and wait for its findings.
    async fn reviewed(&self, implementer: &Value, agent: &str, brief: &str) -> Value {
        let requested = self
            .rpc(
                "review.request",
                json!({"sessionId": implementer, "reviewer": {"type": "new", "agent": agent}, "brief": brief}),
            )
            .await["review"]
            .clone();
        self.review_when(&requested["reviewId"], |review| {
            round_status(review) == "findings_ready"
        })
        .await
    }

    /// The turn a conversation began last, once it has ended.
    async fn last_turn(&self, session: &Value) -> (Value, Value) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            let events = self.events(session).await;
            let started = events
                .iter()
                .rfind(|event| event["event"]["type"] == "turn_started")
                .cloned();
            if let Some(started) = started
                && let Some(ended) = events.iter().find(|event| {
                    event["turnId"] == started["turnId"]
                        && event["event"]["type"] == "turn_completed"
                })
            {
                return (started, ended["event"].clone());
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "no turn of {session} ended"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

/// The findings go back to the implementer when the user returns them: a
/// turn Synchord begins there, labelled with the review, whose message names
/// the reviewer, the revision the findings apply to, the brief, the user's
/// note and the findings. A round is returned once, only once finished, and
/// only into a running conversation.
#[tokio::test]
async fn findings_go_back_to_the_implementer_as_a_turn_synchord_begins() {
    let h = Harness::new().await;
    let implementer = h.create("codex", "Parser work").await;
    h.turn(&implementer, IMPLEMENT).await;
    let head = git(&h.workspace(), &["rev-parse", "HEAD"]);
    let review = h
        .reviewed(&implementer, "claude", "Check two() for off-by-one errors.")
        .await;
    let id = review["reviewId"].clone();
    let tree = review["rounds"][0]["evidence"]["revision"]["tree"]
        .as_str()
        .unwrap()
        .to_owned();

    // Opened from its record, the implementer must be started first.
    h.rpc("session.close", json!({"sessionId": implementer}))
        .await;
    let closed = h
        .call("review.return", json!({"reviewId": id}))
        .await
        .unwrap_err();
    assert!(closed.contains("open it first"), "{closed}");
    h.rpc(
        "session.open",
        json!({"sessionId": implementer, "allowReplacement": false}),
    )
    .await;
    let long = h
        .call(
            "review.return",
            json!({"reviewId": id, "note": "x".repeat(4001)}),
        )
        .await
        .unwrap_err();
    assert!(long.contains("longer than 4,000"), "{long}");

    let returned = h
        .rpc(
            "review.return",
            json!({"reviewId": id, "note": "Fix the first finding only."}),
        )
        .await["review"]
        .clone();
    let round = &returned["rounds"][0];
    assert_eq!(round["status"], "returned", "{returned}");
    assert!(round["returnedAtUnixMs"].is_number(), "{returned}");
    let (started, ended) = h.last_turn(&implementer).await;
    assert_eq!(started["turnId"], round["returnedTurnId"]);
    assert_eq!(
        started["event"]["origin"],
        json!({"type": "review", "review_id": id, "round": 1, "reviewer": "claude"})
    );
    let message = started["event"]["prompt"].as_str().unwrap();
    assert!(
        message.starts_with("Synchord review findings · round 1\n\nClaude Code reviewed your work in its conversation \"Review: Parser work\""),
        "{message}"
    );
    assert!(
        message.contains(&format!("branch main at commit {head}, with the working tree Synchord recorded as Git tree {tree}")),
        "{message}"
    );
    assert!(
        message.contains("The user adds:\n> Fix the first finding only.\n"),
        "{message}"
    );
    assert!(
        message
            .contains("The brief the reviewer was given:\n> Check two() for off-by-one errors.\n"),
        "{message}"
    );
    assert!(
        message.contains(&format!("The findings:\n> Findings (round 1): Check two() for off-by-one errors.. Reviewed tree {tree}.")),
        "{message}"
    );
    // The implementer's Agent was given it as its next message.
    assert_eq!(ended["status"], "completed");
    let turns = std::fs::read_to_string(h.root.path().join("codex-turns.jsonl")).unwrap();
    assert!(
        turns
            .lines()
            .last()
            .unwrap()
            .contains("Synchord review findings"),
        "{turns}"
    );

    // Once only.
    let again = h
        .call("review.return", json!({"reviewId": id}))
        .await
        .unwrap_err();
    assert!(again.contains("already returned"), "{again}");
    // Its status is kept across a restart.
    let h = h.restart().await;
    assert_eq!(
        round_status(&h.reviews(Some(&implementer)).await[0]),
        "returned"
    );
    h.stop().await;
}

/// A round the reviewer is still working on has nothing to return.
#[tokio::test]
async fn a_round_under_review_has_no_findings_to_return() {
    let h = Harness::new().await;
    let implementer = h.create("claude", "Work").await;
    h.turn(
        &implementer,
        "Change it.\nEDIT src/lib.rs :: fn changed() {}",
    )
    .await;
    let requested = h
        .rpc(
            "review.request",
            json!({"sessionId": implementer, "reviewer": {"type": "new", "agent": "codex"}, "brief": "Look closely. HOLD"}),
        )
        .await["review"]
        .clone();
    let id = requested["reviewId"].clone();
    h.review_when(&id, |review| round_status(review) == "reviewing")
        .await;
    let early = h
        .call("review.return", json!({"reviewId": id}))
        .await
        .unwrap_err();
    assert!(early.contains("has not finished"), "{early}");
    h.rpc("review.stop", json!({"reviewId": id})).await;
    h.stop().await;
}

/// Findings apply to the revision they were given. Once the work has left
/// it, they are not returned unless the user returns them marked stale, and
/// the message says which files differ.
#[tokio::test]
async fn findings_the_work_has_left_go_back_only_marked_stale() {
    let h = Harness::new().await;
    let implementer = h.create("codex", "Parser work").await;
    h.turn(&implementer, IMPLEMENT).await;
    let review = h.reviewed(&implementer, "claude", "Check two().").await;
    let id = review["reviewId"].clone();
    let fresh = h.rpc("review.freshness", json!({"reviewId": id})).await;
    assert_eq!(fresh["freshness"], "current", "{fresh}");
    assert_eq!(fresh["changed"], json!([]));

    // The implementer works on before the findings go back.
    h.turn(&implementer, "More.\nEDIT src/extra.rs :: fn extra() {}")
        .await;
    let stale = h.rpc("review.freshness", json!({"reviewId": id})).await;
    assert_eq!(stale["freshness"], "stale", "{stale}");
    assert_eq!(
        stale["changed"],
        json!([{"path": "src/extra.rs", "status": "A", "added": 1, "removed": 0}])
    );
    assert_ne!(
        stale["current"]["workspaceTree"],
        review["rounds"][0]["evidence"]["revision"]["workspaceTree"]
    );
    let refused = h
        .call("review.return", json!({"reviewId": id}))
        .await
        .unwrap_err();
    assert!(refused.contains("-32042"), "{refused}");
    assert!(
        refused.contains("The work has changed since this review (src/extra.rs)"),
        "{refused}"
    );
    assert_eq!(round_status(&h.reviews(None).await[0]), "findings_ready");

    let returned = h
        .rpc(
            "review.return",
            json!({"reviewId": id, "acknowledgeStale": true}),
        )
        .await["review"]
        .clone();
    assert_eq!(returned["rounds"][0]["status"], "returned");
    assert_eq!(returned["rounds"][0]["returnedStale"], true);
    let (started, _) = h.last_turn(&implementer).await;
    let message = started["event"]["prompt"].as_str().unwrap();
    assert!(
        message.contains(
            "The work has changed since that revision; these files differ now: src/extra.rs."
        ),
        "{message}"
    );
    h.stop().await;
}

/// After the findings went back and the implementer revised, the same
/// reviewer takes another round: the evidence runs from the revision it
/// reviewed, with only the turns and checks since, and the reviewer is told
/// it is a later round.
#[tokio::test]
async fn the_same_reviewer_takes_another_round_on_what_changed_since() {
    let h = Harness::new().await;
    let implementer = h.create("codex", "Parser work").await;
    h.turn(&implementer, IMPLEMENT).await;
    let review = h
        .reviewed(&implementer, "claude", "Check two() for off-by-one errors.")
        .await;
    let id = review["reviewId"].clone();
    let reviewer = review["reviewerSessionId"].clone();
    let first_tree = review["rounds"][0]["evidence"]["revision"]["tree"]
        .as_str()
        .unwrap()
        .to_owned();
    h.rpc("review.return", json!({"reviewId": id})).await;
    // The findings turn, then a revision.
    h.last_turn(&implementer).await;
    h.turn(
        &implementer,
        "Fix two().\nEDIT src/lib.rs :: fn one() {}\\nfn two() -> u8 { 2 }\nRUN npx vitest run => 0 :: all passed",
    )
    .await;

    let prepared = h
        .rpc(
            "review.prepare",
            json!({"sessionId": implementer, "reviewId": id}),
        )
        .await;
    let evidence = &prepared["evidence"];
    assert_eq!(evidence["sinceRound"], 1, "{prepared}");
    assert_eq!(evidence["base"], first_tree.as_str());
    assert_eq!(
        evidence["files"],
        json!([{"path": "src/lib.rs", "status": "M", "added": 1, "removed": 1}])
    );
    // Only what ran since round 1: the failing check was run again and passed.
    assert_eq!(
        evidence["checks"],
        json!([{"command": "npx vitest run", "outcome": "passed", "exitCode": 0}])
    );
    assert_eq!(evidence["turns"], 2);
    let text = prepared["evidenceText"].as_str().unwrap();
    assert!(
        text.starts_with("---\nSynchord review request · round 2\n"),
        "{text}"
    );

    // Its reviewer must be running: opened from its record, it is started.
    h.rpc("session.close", json!({"sessionId": reviewer})).await;
    let closed = h
        .call(
            "review.next",
            json!({"reviewId": id, "brief": "Check the fix."}),
        )
        .await
        .unwrap_err();
    assert!(closed.contains("open it first"), "{closed}");
    h.rpc(
        "session.open",
        json!({"sessionId": reviewer, "allowReplacement": false}),
    )
    .await;
    let next = h
        .rpc(
            "review.next",
            json!({
                "reviewId": id,
                "brief": "Check the fix.",
                "expectedWorkspaceTree": evidence["revision"]["workspaceTree"],
            }),
        )
        .await["review"]
        .clone();
    assert_eq!(next["reviewerSessionId"], reviewer);
    assert_eq!(next["rounds"].as_array().unwrap().len(), 2);
    let done = h
        .review_when(&id, |review| {
            review["rounds"][1]["status"] == "findings_ready"
        })
        .await;
    let second_tree = done["rounds"][1]["evidence"]["revision"]["tree"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(second_tree, first_tree);
    let findings = h
        .rpc("review.findings", json!({"reviewId": id, "round": 2}))
        .await;
    assert_eq!(
        findings["findings"],
        format!("Findings (round 2): Check the fix.. Reviewed tree {second_tree}.")
    );
    // The reviewer's own conversation got the second request, as a later round.
    let (started, _) = h.last_turn(&reviewer).await;
    let sent = started["event"]["prompt"].as_str().unwrap();
    assert!(
        sent.starts_with("Check the fix.\n\n---\nSynchord review request · round 2\n"),
        "{sent}"
    );
    assert!(
        sent.contains("You reviewed work from Codex's conversation \"Parser work\" in round 1. Your findings were given back to it"),
        "{sent}"
    );
    assert!(
        sent.contains(&format!(
            "The revision you reviewed in round 1 was Git tree {first_tree}."
        )),
        "{sent}"
    );
    assert!(sent.contains("Changes since round 1: 1 file"), "{sent}");
    assert!(
        sent.contains("> Synchord gave it the findings of review round 1."),
        "{sent}"
    );
    assert!(!sent.contains("1 test failed"), "{sent}");
    // Both rounds are one review, found from either side.
    assert_eq!(h.reviews(Some(&implementer)).await.len(), 1);
    assert_eq!(h.reviews(Some(&reviewer)).await.len(), 1);
    h.stop().await;
}

/// The prompts a conversation's turns began with, and their origins.
async fn turns_started(h: &Harness, session: &Value) -> Vec<(String, Value)> {
    h.events(session)
        .await
        .into_iter()
        .filter(|event| event["event"]["type"] == "turn_started")
        .map(|event| {
            (
                event["event"]["prompt"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                event["event"]["origin"].clone(),
            )
        })
        .collect()
}

/// The roadmap's acceptance for stage 5, from `implementer` to `reviewer`:
/// implement, inspect, request another Agent's review, return its findings,
/// revise, review and return again; then stop the service, reopen both
/// conversations, and find the relationship and every round's evidence and
/// findings as they were, and the review able to go on.
async fn a_whole_review_survives_reopening(implementer_agent: &str, reviewer_agent: &str) {
    let h = Harness::new().await;
    let implementer = h.create(implementer_agent, "Parser work").await;
    h.turn(&implementer, IMPLEMENT).await;
    let inspected = h
        .rpc("review.prepare", json!({"sessionId": implementer}))
        .await;
    let requested = h
        .rpc(
            "review.request",
            json!({
                "sessionId": implementer,
                "reviewer": {"type": "new", "agent": reviewer_agent},
                "brief": "Check two() for off-by-one errors.",
                "expectedWorkspaceTree": inspected["evidence"]["revision"]["workspaceTree"],
            }),
        )
        .await["review"]
        .clone();
    let id = requested["reviewId"].clone();
    let reviewer = requested["reviewerSessionId"].clone();
    assert_eq!(requested["reviewerAgent"], reviewer_agent);
    h.review_when(&id, |review| round_status(review) == "findings_ready")
        .await;
    h.rpc("review.return", json!({"reviewId": id})).await;
    h.last_turn(&implementer).await;
    h.turn(
        &implementer,
        "Fix two().\nEDIT src/lib.rs :: fn one() {}\\nfn two() -> u8 { 2 }\nRUN npx vitest run => 0 :: all passed",
    )
    .await;
    let revised = h
        .rpc(
            "review.prepare",
            json!({"sessionId": implementer, "reviewId": id}),
        )
        .await;
    h.rpc(
        "review.next",
        json!({
            "reviewId": id,
            "brief": "Check the fix.",
            "expectedWorkspaceTree": revised["evidence"]["revision"]["workspaceTree"],
        }),
    )
    .await;
    h.review_when(&id, |review| {
        review["rounds"][1]["status"] == "findings_ready"
    })
    .await;
    h.rpc(
        "review.return",
        json!({"reviewId": id, "note": "Thanks; nothing more."}),
    )
    .await;
    h.last_turn(&implementer).await;

    let before = h.reviews(None).await;
    assert_eq!(before.len(), 1);
    let findings: Vec<Value> = futures_rounds(&h, &id, 2).await;
    let asked = turns_started(&h, &reviewer).await;
    let told = turns_started(&h, &implementer).await;
    assert_eq!(asked.len(), 2, "{asked:?}");
    assert_eq!(told.len(), 4, "{told:?}");

    let h = h.restart().await;
    // Read from their records, both show the relationship and nothing starts.
    for side in [&implementer, &reviewer] {
        let opened = h
            .rpc(
                "session.open",
                json!({"sessionId": side, "deferStart": true}),
            )
            .await;
        assert_eq!(opened["dormant"], true, "{opened:#}");
        assert_eq!(h.reviews(Some(side)).await, before);
    }
    assert_eq!(futures_rounds(&h, &id, 2).await, findings);
    assert_eq!(turns_started(&h, &reviewer).await, asked);
    assert_eq!(turns_started(&h, &implementer).await, told);
    // Each request carried its round's evidence, and each return its round.
    let first_tree = before[0]["rounds"][0]["evidence"]["revision"]["tree"]
        .as_str()
        .unwrap();
    assert!(asked[0].0.contains("Synchord review request · round 1"));
    assert!(asked[1].0.contains("Synchord review request · round 2"));
    assert!(
        asked[1].0.contains(&format!(
            "The revision you reviewed in round 1 was Git tree {first_tree}."
        )),
        "{}",
        asked[1].0
    );
    let returns: Vec<&Value> = told
        .iter()
        .filter(|(_, origin)| origin["type"] == "review")
        .map(|(_, origin)| origin)
        .collect();
    assert_eq!(
        returns,
        [
            &json!({"type": "review", "review_id": id, "round": 1, "reviewer": reviewer_agent}),
            &json!({"type": "review", "review_id": id, "round": 2, "reviewer": reviewer_agent}),
        ]
    );
    let state = h.rpc("state.snapshot", json!({})).await;
    let stored = state["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|session| session["sessionId"] == reviewer)
        .unwrap()
        .clone();
    assert_eq!(stored["title"], "Review: Parser work");
    assert_eq!(stored["agent"], reviewer_agent);

    // Started again, the two go on where they were.
    for side in [&implementer, &reviewer] {
        h.rpc(
            "session.open",
            json!({"sessionId": side, "allowReplacement": false}),
        )
        .await;
    }
    let fresh = h.rpc("review.freshness", json!({"reviewId": id})).await;
    assert_eq!(fresh["freshness"], "current", "{fresh}");
    h.turn(&implementer, "Polish.\nEDIT src/extra.rs :: fn extra() {}")
        .await;
    let stale = h.rpc("review.freshness", json!({"reviewId": id})).await;
    assert_eq!(stale["freshness"], "stale", "{stale}");
    assert_eq!(stale["changed"][0]["path"], "src/extra.rs");
    h.rpc(
        "review.next",
        json!({"reviewId": id, "brief": "Check the polish."}),
    )
    .await;
    let third = h
        .review_when(&id, |review| {
            review["rounds"][2]["status"] == "findings_ready"
        })
        .await;
    assert_eq!(third["rounds"][2]["evidence"]["sinceRound"], 2);
    assert_eq!(
        third["rounds"][2]["evidence"]["files"],
        json!([{"path": "src/extra.rs", "status": "A", "added": 1, "removed": 0}])
    );
    assert_eq!(third["reviewerSessionId"], reviewer);
    h.stop().await;
}

/// Each round's findings, as `review.findings` reads them.
async fn futures_rounds(h: &Harness, review: &Value, rounds: u32) -> Vec<Value> {
    let mut read = Vec::new();
    for round in 1..=rounds {
        read.push(
            h.rpc(
                "review.findings",
                json!({"reviewId": review, "round": round}),
            )
            .await,
        );
    }
    read
}

#[tokio::test]
async fn a_codex_implementation_reviewed_by_claude_code_survives_reopening() {
    a_whole_review_survives_reopening("codex", "claude").await;
}

#[tokio::test]
async fn a_claude_code_implementation_reviewed_by_codex_survives_reopening() {
    a_whole_review_survives_reopening("claude", "codex").await;
}

/// A round the service stopped under is settled from the reviewer's record
/// when the service comes back, keeps its evidence, and the review goes on
/// with another round.
#[tokio::test]
async fn a_round_the_service_stopped_under_is_settled_and_the_review_goes_on() {
    let h = Harness::new().await;
    let implementer = h.create("claude", "Work").await;
    h.turn(
        &implementer,
        "Change it.\nEDIT src/lib.rs :: fn changed() {}",
    )
    .await;
    let requested = h
        .rpc(
            "review.request",
            json!({"sessionId": implementer, "reviewer": {"type": "new", "agent": "codex"}, "brief": "Look closely. HOLD"}),
        )
        .await["review"]
        .clone();
    let id = requested["reviewId"].clone();
    let reviewer = requested["reviewerSessionId"].clone();
    h.review_when(&id, |review| round_status(review) == "reviewing")
        .await;
    let h = h.restart().await;
    let settled = h.reviews(None).await[0].clone();
    let status = round_status(&settled).to_owned();
    assert!(status == "interrupted" || status == "stopped", "{settled}");
    assert!(settled["rounds"][0]["finishedAtUnixMs"].is_number());
    assert_eq!(
        settled["rounds"][0]["evidence"],
        requested["rounds"][0]["evidence"]
    );
    for side in [&implementer, &reviewer] {
        h.rpc(
            "session.open",
            json!({"sessionId": side, "allowReplacement": false}),
        )
        .await;
    }
    h.rpc(
        "review.next",
        json!({"reviewId": id, "brief": "Look again."}),
    )
    .await;
    let done = h
        .review_when(&id, |review| {
            review["rounds"][1]["status"] == "findings_ready"
        })
        .await;
    // Nothing was reviewed before: the second round starts from the commit.
    assert!(done["rounds"][1]["evidence"].get("sinceRound").is_none());
    assert_eq!(done["rounds"][1]["round"], 2);
    h.stop().await;
}

/// Stage 5 for Grok Build, Muse Code and Antigravity: each implements and is
/// reviewed by another of them, and the review runs its course -- evidence
/// with the checks as that Agent reports them, findings, their return as a
/// turn, a restart and reopening, and a second round from the first one's
/// tree.
async fn a_review_between(implementer_agent: &str, reviewer_agent: &str, checks: Value) {
    let h = Harness::new().await;
    let implementer = h.create(implementer_agent, "Parser work").await;
    h.turn(&implementer, IMPLEMENT).await;
    assert_eq!(
        std::fs::read_to_string(h.workspace().join("src/lib.rs")).unwrap(),
        "fn one() {}\\nfn two() {}\n",
        "{implementer_agent} did not edit in its workspace"
    );
    let prepared = h
        .rpc("review.prepare", json!({"sessionId": implementer}))
        .await;
    assert_eq!(prepared["evidence"]["checks"], checks, "{prepared}");
    assert_eq!(
        prepared["evidence"]["files"],
        json!([{"path": "src/lib.rs", "status": "M", "added": 1, "removed": 1}])
    );
    let review = h
        .reviewed(&implementer, reviewer_agent, "Check two().")
        .await;
    let id = review["reviewId"].clone();
    let reviewer = review["reviewerSessionId"].clone();
    let tree = review["rounds"][0]["evidence"]["revision"]["tree"]
        .as_str()
        .unwrap()
        .to_owned();
    // The failed check's output reaches the reviewer.
    let (asked, _) = h.last_turn(&reviewer).await;
    assert!(
        asked["event"]["prompt"]
            .as_str()
            .unwrap()
            .contains("1 test failed: two.test.ts"),
        "{asked}"
    );
    let findings = h.rpc("review.findings", json!({"reviewId": id})).await;
    assert_eq!(
        findings["findings"],
        format!("Findings (round 1): Check two().. Reviewed tree {tree}."),
        "{reviewer_agent} did not answer the request"
    );
    h.rpc("review.return", json!({"reviewId": id})).await;
    let (started, ended) = h.last_turn(&implementer).await;
    assert_eq!(started["event"]["origin"]["type"], "review");
    assert!(
        started["event"]["prompt"]
            .as_str()
            .unwrap()
            .starts_with("Synchord review findings · round 1"),
        "{started}"
    );
    assert_eq!(ended["status"], "completed", "{ended}");
    h.turn(
        &implementer,
        "Fix two().\nEDIT src/lib.rs :: fn one() {}\\nfn two() -> u8 { 2 }",
    )
    .await;

    let before = h.reviews(None).await;
    let h = h.restart().await;
    assert_eq!(h.reviews(Some(&reviewer)).await, before);
    for side in [&implementer, &reviewer] {
        h.rpc(
            "session.open",
            json!({"sessionId": side, "allowReplacement": false}),
        )
        .await;
    }
    h.rpc(
        "review.next",
        json!({"reviewId": id, "brief": "Check the fix."}),
    )
    .await;
    let done = h
        .review_when(&id, |review| {
            review["rounds"][1]["status"] == "findings_ready"
        })
        .await;
    assert_eq!(done["rounds"][1]["evidence"]["sinceRound"], 1);
    let second = h
        .rpc("review.findings", json!({"reviewId": id, "round": 2}))
        .await;
    assert!(
        second["findings"]
            .as_str()
            .unwrap()
            .starts_with("Findings (round 2): Check the fix.."),
        "{second}"
    );
    let (asked, _) = h.last_turn(&reviewer).await;
    assert!(
        asked["event"]["prompt"]
            .as_str()
            .unwrap()
            .contains(&format!(
                "The revision you reviewed in round 1 was Git tree {tree}."
            )),
        "{asked}"
    );
    h.stop().await;
}

#[tokio::test]
async fn grok_build_reviews_muse_codes_work() {
    // Muse Code reports whether a command failed, not its code.
    a_review_between(
        "muse",
        "grok",
        json!([
            {"command": "cargo test", "outcome": "completed"},
            {"command": "npx vitest run", "outcome": "failed"}
        ]),
    )
    .await;
}

#[tokio::test]
async fn antigravity_reviews_grok_builds_work() {
    // Grok Build reports each command's exit code.
    a_review_between(
        "grok",
        "antigravity",
        json!([
            {"command": "cargo test", "outcome": "passed", "exitCode": 0},
            {"command": "npx vitest run", "outcome": "failed", "exitCode": 1}
        ]),
    )
    .await;
}

#[tokio::test]
async fn muse_code_reviews_antigravitys_work() {
    // The desktop server reports actual command exit codes.
    a_review_between(
        "antigravity",
        "muse",
        json!([
            {"command": "cargo test", "outcome": "passed", "exitCode": 0},
            {"command": "npx vitest run", "outcome": "failed", "exitCode": 1}
        ]),
    )
    .await;
}

/// An existing Grok Build, Muse Code or Antigravity conversation takes a
/// review, its round can be stopped, and it then takes the next one. Grok
/// Build, Muse Code and Antigravity cancel their native invocation and retain
/// the original conversation for the next round.
#[tokio::test]
async fn existing_grok_muse_and_antigravity_reviewers_stop_and_go_on() {
    let h = Harness::new().await;
    let implementer = h.create("codex", "Codex work").await;
    h.turn(&implementer, IMPLEMENT).await;
    for agent in ["grok", "muse", "antigravity"] {
        let reviewer = h.create(agent, "Standing reviewer").await;
        let requested = h
            .rpc(
                "review.request",
                json!({
                    "sessionId": implementer,
                    "reviewer": {"type": "existing", "sessionId": reviewer},
                    "brief": "Look closely. HOLD",
                }),
            )
            .await["review"]
            .clone();
        let review = requested["reviewId"].clone();
        assert_eq!(requested["reviewerAgent"], agent);
        h.review_when(&review, |review| round_status(review) == "reviewing")
            .await;
        let stopped = h.rpc("review.stop", json!({"reviewId": review})).await["review"].clone();
        assert_eq!(round_status(&stopped), "stopped", "{agent}: {stopped}");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let ended = h.events(&reviewer).await.into_iter().find(|event| {
                event["event"]["type"] == "turn_completed"
                    && event["turnId"] == stopped["rounds"][0]["requestTurnId"]
            });
            if let Some(ended) = ended {
                assert_eq!(ended["event"]["status"], "cancelled", "{agent}: {ended}");
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "{agent}'s turn never stopped"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }

        h.rpc(
            "review.next",
            json!({"reviewId": review, "brief": "Look again."}),
        )
        .await;
        let done = h
            .review_when(&review, |review| {
                review["rounds"][1]["status"] == "findings_ready"
            })
            .await;
        assert_eq!(done["rounds"][0]["status"], "stopped", "{agent}: {done}");
        let findings = h
            .rpc("review.findings", json!({"reviewId": review, "round": 2}))
            .await;
        assert!(
            findings["findings"]
                .as_str()
                .unwrap()
                .starts_with("Findings (round 2): Look again.."),
            "{agent}: {findings}"
        );
    }
    h.stop().await;
}
