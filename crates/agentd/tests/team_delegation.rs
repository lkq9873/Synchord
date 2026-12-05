//! Agent-led delegation through the production service and stand-in
//! CLIs: a Claude Code lead calls Synchord's team tool over the MCP server its
//! launch names, a Codex lead through its dynamic tool, and heads on other
//! Agents report back. No vendor login, model or account is involved.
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

#[path = "team_delegation/brief_is_not_a_command.rs"]
mod brief_is_not_a_command;
#[path = "team_delegation/worktree_startup.rs"]
mod worktree_startup;

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
    team_changes: Arc<Mutex<Vec<Value>>>,
}

fn install(root: &Path, name: &str, source: &str) -> PathBuf {
    let path = root.join(name);
    std::fs::write(&path, source).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

impl Harness {
    async fn new() -> Self {
        Self::start(tempfile::tempdir().unwrap(), &[]).await
    }

    async fn with_env(env: &[(&str, &str)]) -> Self {
        Self::start(tempfile::tempdir().unwrap(), env).await
    }

    async fn start(root: tempfile::TempDir, env: &[(&str, &str)]) -> Self {
        let claude = install(
            root.path(),
            "claude",
            include_str!("fixtures/team-claude.py"),
        );
        let codex = install(root.path(), "codex", include_str!("fixtures/team-codex.py"));
        let grok = install(
            root.path(),
            "grok",
            include_str!("fixtures/grok-permission-modes.py"),
        );
        std::fs::create_dir_all(root.path().join("work")).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_CLAUDE_PATH", &claude)
            .env("SYNCHORD_CODEX_PATH", &codex)
            .env("SYNCHORD_GROK_PATH", &grok)
            .env("SYNCHORD_MUSE_PATH", root.path().join("missing-muse"))
            .env("SYNCHORD_ANTIGRAVITY_PATH", root.path().join("missing-agy"))
            .env("SYNCHORD_SESSION_LAUNCH_TIMEOUT_MS", "20000")
            .envs(env.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, mut inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        let team_changes = Arc::new(Mutex::new(Vec::new()));
        let (recorded, answers) = (team_changes.clone(), client.clone());
        tokio::spawn(async move {
            while let Some(inbound) = inbox.recv().await {
                match inbound {
                    RpcInbound::Notification(notification)
                        if notification.method == "team.changed" =>
                    {
                        recorded.lock().unwrap().push(notification.params);
                    }
                    // Heads start in automatic approval; nothing here asks.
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
            team_changes,
        }
    }

    /// Stop the service and start another on the same state.
    async fn restart(mut self) -> Self {
        let _ = self.call("agentd.shutdown", json!({})).await;
        let _ = timeout(Duration::from_secs(5), self.child.wait()).await;
        Self::start(self.root, &[]).await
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

    async fn create(&self, agent: &str, team: Option<Value>) -> Result<Value, String> {
        let mut params = json!({"workspacePath": self.workspace(), "agent": agent});
        if agent != "grok" {
            params["transport"] = json!("native");
        }
        if let Some(team) = team {
            params["team"] = team;
        }
        self.call("session.create", params)
            .await
            .map(|created| created["snapshot"]["sessionId"].clone())
    }

    async fn start_turn(&self, session: &Value, prompt: &str) -> Value {
        self.rpc(
            "turn.start",
            json!({"sessionId": session, "prompt": prompt}),
        )
        .await["turnId"]
            .clone()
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

    async fn completion(&self, session: &Value, turn: &Value) -> Value {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(event) = self.events(session).await.into_iter().find(|event| {
                event["turnId"] == *turn && event["event"]["type"] == "turn_completed"
            }) {
                return event["event"].clone();
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "turn {turn} never completed"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn team(&self, lead: &Value) -> Value {
        self.rpc("team.get", json!({"sessionId": lead})).await["team"].clone()
    }

    /// The team once `ready` holds, or a panic naming what it was instead.
    async fn team_when(&self, lead: &Value, ready: impl Fn(&Value) -> bool) -> Value {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            let team = self.team(lead).await;
            if ready(&team) {
                return team;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "team never ready: {team}"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    fn lines(&self, name: &str) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join(name))
            .unwrap_or_default()
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    /// Each team call a lead stand-in made, with the answer as text.
    fn results(&self) -> Vec<(Value, String, bool)> {
        self.lines("team-results.jsonl")
            .into_iter()
            .map(|entry| {
                let answer = &entry["answer"];
                let (text, error) = if answer.get("result").is_some() {
                    let result = &answer["result"];
                    (
                        result["content"][0]["text"].clone(),
                        result["isError"] == true,
                    )
                } else {
                    (
                        answer["contentItems"][0]["text"].clone(),
                        answer["success"] != true,
                    )
                };
                (
                    entry["call"].clone(),
                    text.as_str().unwrap_or_default().to_owned(),
                    error,
                )
            })
            .collect()
    }

    fn claude_launches(&self) -> Vec<Vec<String>> {
        self.lines("claude-argv.jsonl")
            .into_iter()
            .map(|entry| {
                serde_json::from_value::<Vec<String>>(entry["argv"].clone()).unwrap_or_default()
            })
            .collect()
    }

    async fn stop(mut self) {
        let _ = self.call("agentd.shutdown", json!({})).await;
        let _ = timeout(Duration::from_secs(5), self.child.wait()).await;
    }
}

fn delegate(calls: Value) -> String {
    format!("delegate:{}", json!({ "calls": calls }))
}

fn parsed(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|_| panic!("not JSON: {text}"))
}

fn flag<'a>(argv: &'a [String], name: &str) -> Option<&'a str> {
    argv.iter()
        .position(|argument| argument == name)
        .and_then(|index| argv.get(index + 1))
        .map(String::as_str)
}

fn team_on(agents: &[&str], max_active: u8) -> Value {
    json!({"enabled": true, "agents": agents, "maxActive": max_active})
}

/// A Claude Code lead starts a Codex head and a Grok Build head, waits for
/// both, and their reports come back as its tool result. The heads are
/// ordinary, titled conversations in its workspace, linked to it, told who
/// sent them, and closed once their briefs end.
#[tokio::test]
async fn a_claude_lead_starts_heads_on_two_other_agents_and_gets_their_reports() {
    let h = Harness::new().await;
    let lead = h
        .create("claude", Some(team_on(&["codex", "grok"], 2)))
        .await
        .unwrap();
    // The lead's process loaded the team server, and Claude may call its tool
    // without asking: the user's switch is the authority.
    let launch = h.claude_launches().pop().unwrap();
    let config: Value = serde_json::from_str(flag(&launch, "--mcp-config").unwrap()).unwrap();
    assert_eq!(
        config["mcpServers"]["synchord_team"]["args"],
        json!(["--browser-mcp", "synchord_team"])
    );
    assert!(
        config["mcpServers"]["synchord_team"].get("env").is_none(),
        "team MCP token must travel via Claude Code's environment, not --mcp-config: {config}"
    );
    assert!(
        !launch.iter().any(|arg| arg.contains("TOKEN")),
        "no tool channel token in Claude Code's arguments: {launch:?}"
    );
    assert!(
        flag(&launch, "--allowedTools")
            .unwrap()
            .split(',')
            .any(|tool| tool == "mcp__synchord_team__synchord_team"),
        "{launch:?}"
    );
    // The lead's policy is in its system prompt, where it outweighs a tool's
    // description: the switch is the user's request, and it delegates first.
    let policy = flag(&launch, "--append-system-prompt").unwrap();
    assert!(
        policy.contains("Switching the team on is the user asking you to use heads"),
        "{policy}"
    );
    assert!(policy.contains("Delegate first, work second"), "{policy}");

    let turn = h
        .start_turn(
            &lead,
            &delegate(json!([
                {"action":"start","agent":"codex","title":"Parser","brief":"Fix the parser in src/parse.rs.\nRun its tests."},
                {"action":"start","agent":"grok","title":"Docs","brief":"Document the parser in docs/parser.md."},
                {"action":"wait","mode":"all","timeoutSeconds":60},
                {"action":"wait"},
                {"action":"list"}
            ])),
        )
        .await;
    let completed = h.completion(&lead, &turn).await;
    assert_eq!(completed["status"], "completed", "{completed}");

    let listed = h.lines("team-tools.jsonl");
    assert_eq!(
        listed[0]["result"]["tools"][0]["name"], "synchord_team",
        "{listed:?}"
    );
    let results = h.results();
    assert_eq!(results.len(), 5, "{results:?}");
    assert!(results.iter().all(|(_, _, error)| !error), "{results:?}");
    let first = parsed(&results[0].1);
    assert_eq!(first["head"], "h1");
    // A lead naming an Agent gets that Agent's first free member.
    assert_eq!(first["member"], "codex-1");
    assert_eq!(parsed(&results[1].1)["head"], "h2");
    let waited = parsed(&results[2].1);
    assert_eq!(waited["running"], json!([]), "{waited}");
    let reports: Vec<_> = waited["finished"]
        .as_array()
        .unwrap()
        .iter()
        .map(|head| {
            (
                head["head"].as_str().unwrap().to_owned(),
                head["status"].as_str().unwrap().to_owned(),
                head["report"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        reports,
        [
            (
                "h1".to_owned(),
                "completed".to_owned(),
                "Codex head report: Fix the parser in src/parse.rs.".to_owned()
            ),
            (
                "h2".to_owned(),
                "completed".to_owned(),
                "Grok head report: Document the parser in docs/parser.md.".to_owned()
            ),
        ]
    );
    // A report is returned once.
    assert_eq!(parsed(&results[3].1)["finished"], json!([]));
    let list = parsed(&results[4].1);
    assert_eq!(list["enabled"], true);
    // Each member, by name, with its Agent.
    assert_eq!(
        list["members"],
        json!([{"member": "codex-1", "agent": "codex"}, {"member": "grok-1", "agent": "grok"}])
    );
    assert!(
        list["heads"]
            .as_array()
            .unwrap()
            .iter()
            .all(|head| head["reported"] == true)
    );

    // Ordinary conversations, in the lead's workspace, titled and linked.
    let state = h.rpc("state.snapshot", json!({})).await;
    let team = h
        .team_when(&lead, |team| {
            team["heads"]
                .as_array()
                .is_some_and(|heads| heads.iter().all(|head| head["live"] == false))
        })
        .await;
    assert!(team.get("leadUnavailable").is_none(), "{team}");
    for (index, (agent, title)) in [("codex", "Parser"), ("grok", "Docs")].iter().enumerate() {
        let head = &team["heads"][index];
        assert_eq!(head["agent"], *agent);
        assert_eq!(head["status"], "completed");
        let stored = state["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|session| session["sessionId"] == head["sessionId"])
            .unwrap();
        assert_eq!(stored["title"], *title);
        assert_eq!(stored["workspacePath"], json!(h.workspace()));
        assert_eq!(stored["teamLead"]["leadSessionId"], lead);
        assert_eq!(stored["teamLead"]["handle"], head["handle"]);
    }
    let lead_stored = state["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|session| session["sessionId"] == lead)
        .unwrap();
    assert!(lead_stored.get("teamLead").is_none());

    // What the head was told is what its conversation shows: the brief and a
    // footer naming the lead.
    let brief = h
        .events(&team["heads"][0]["sessionId"])
        .await
        .into_iter()
        .find(|event| event["event"]["type"] == "turn_started")
        .unwrap();
    let prompt = brief["event"]["prompt"].as_str().unwrap();
    assert!(
        prompt.starts_with("Fix the parser in src/parse.rs."),
        "{prompt}"
    );
    assert!(
        prompt.contains("Sent by Synchord for the lead conversation")
            && prompt.contains("(Claude Code)"),
        "{prompt}"
    );
    assert_eq!(brief["turnId"], team["heads"][0]["briefTurnId"]);

    // The lead's transcript shows its calls as MCP tool rows.
    let rows = h
        .events(&lead)
        .await
        .into_iter()
        .filter(|event| {
            event["event"]["type"] == "tool_call" && event["event"]["detail"]["type"] == "mcp"
        })
        .collect::<Vec<_>>();
    assert!(
        rows.iter()
            .any(|row| row["event"]["detail"]["server"] == "synchord_team"),
        "{rows:?}"
    );
    // The desktop heard of each head as it started and finished.
    assert!(h.team_changes.lock().unwrap().len() >= 4);
    h.stop().await;
}

/// A Codex lead's new thread carries the team tool, and a call from its
/// running turn starts a Claude Code head whose report comes back.
#[tokio::test]
async fn a_codex_lead_delegates_through_its_dynamic_tool() {
    let h = Harness::new().await;
    let prompt = "Report the files each member inspected.";
    let lead = h
        .rpc(
            "session.create",
            json!({
                "workspacePath": h.workspace(), "agent": "codex", "transport": "native",
                "team": team_on(&["claude"], 1), "appendSystemPrompt": prompt,
            }),
        )
        .await["snapshot"]["sessionId"]
        .clone();
    let started = h.lines("codex-threads.jsonl");
    assert_eq!(started[0]["params"]["developerInstructions"], prompt);
    let tools = &started[0]["params"]["dynamicTools"];
    assert!(
        tools
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["name"] == "synchord_team" && tool["type"] == "function"),
        "{tools}"
    );
    let turn = h
        .start_turn(
            &lead,
            &delegate(json!([
                {"action":"start","agent":"claude","brief":"Review the error handling in src/io.rs."},
                {"action":"wait","heads":["h1"],"timeoutSeconds":60}
            ])),
        )
        .await;
    let completed = h.completion(&lead, &turn).await;
    assert_eq!(completed["status"], "completed", "{completed}");
    let results = h.results();
    assert_eq!(results.len(), 2, "{results:?}");
    assert!(!results[0].2, "{results:?}");
    // Without a title, the brief's first line names the head.
    assert_eq!(
        parsed(&results[0].1)["title"],
        "Review the error handling in src/io.rs."
    );
    let waited = parsed(&results[1].1);
    assert_eq!(
        waited["finished"][0]["report"],
        "Claude head report: Review the error handling in src/io.rs."
    );
    let team = h.team(&lead).await;
    assert!(team.get("leadUnavailable").is_none(), "{team}");
    assert_eq!(team["heads"][0]["agent"], "claude");
    assert_eq!(team["heads"][0]["status"], "completed");

    // The policy rides in the turn's developer context, never in the user's
    // words: in full the first time, then as a reminder.
    let turn = h.start_turn(&lead, "Anything else?").await;
    h.completion(&lead, &turn).await;
    let turns = h.lines("codex-turns.jsonl");
    let first = turns[0]["context"]["synchord_team"].clone();
    assert_eq!(first["kind"], "application");
    let first = first["value"].as_str().unwrap();
    assert!(first.contains("Delegate first, work second"), "{first}");
    assert!(
        first.contains("Your members: claude-1 (Claude Code). Each takes one part at a time"),
        "{first}"
    );
    assert_eq!(turns[1]["text"], "Anything else?");
    let reminder = turns[1]["context"]["synchord_team"]["value"]
        .as_str()
        .unwrap();
    assert!(
        reminder.starts_with("Synchord team: still on"),
        "{reminder}"
    );
    h.stop().await;
}

/// A member starts on the model and effort the user set for it; settings
/// from before members (one choice per Agent) become members with it; a
/// blank choice is the Agent's default.
#[tokio::test]
async fn a_member_starts_on_the_model_and_effort_the_user_set() {
    let h = Harness::new().await;
    let mut team = team_on(&["codex"], 1);
    team["models"] =
        json!([{"agent": "codex", "model": "fixture-deep", "reasoningEffort": "high"}]);
    let lead = h.create("claude", Some(team)).await.unwrap();
    let policy = flag(
        &h.claude_launches().pop().unwrap(),
        "--append-system-prompt",
    )
    .unwrap()
    .to_owned();
    assert!(policy.contains("Delegate first"), "{policy}");
    let turn = h
        .start_turn(
            &lead,
            &delegate(json!([
                {"action":"start","agent":"codex","brief":"Tidy the parser."},
                {"action":"wait","heads":["h1"],"timeoutSeconds":60}
            ])),
        )
        .await;
    h.completion(&lead, &turn).await;
    let results = h.results();
    assert!(!results[0].2, "{results:?}");
    let turns = h.lines("codex-turns.jsonl");
    assert_eq!(turns[0]["model"], "fixture-deep", "{turns:?}");
    assert_eq!(turns[0]["effort"], "high", "{turns:?}");
    // Kept as a member; a blank choice is the Agent's default.
    assert_eq!(
        h.team(&lead).await["settings"]["members"],
        json!([{"agent": "codex", "model": "fixture-deep", "reasoningEffort": "high"}])
    );
    h.rpc(
        "team.configure",
        json!({"sessionId": lead, "settings": {"enabled": true, "minutesPerHead": 30, "worktrees": false,
               "members": [{"agent": "codex", "model": "  ", "reasoningEffort": ""}]}}),
    )
    .await;
    assert_eq!(
        h.team(&lead).await["settings"]["members"],
        json!([{"agent": "codex"}])
    );
    h.stop().await;
}

/// Two members of one Agent start on the models and efforts the user set for
/// each: named by the lead, or the first free one of an Agent the lead
/// names; a member takes one part at a time; an unknown member is refused
/// with the ones there are.
#[tokio::test]
async fn members_of_one_agent_start_on_what_the_user_set_for_each() {
    let h = Harness::new().await;
    let team = json!({"enabled": true, "minutesPerHead": 30, "worktrees": false, "members": [
        {"agent": "codex", "model": "fixture", "reasoningEffort": "low"},
        {"agent": "codex", "model": "fixture-deep", "reasoningEffort": "high"}
    ]});
    let lead = h.create("claude", Some(team)).await.unwrap();
    let policy = flag(
        &h.claude_launches().pop().unwrap(),
        "--append-system-prompt",
    )
    .unwrap()
    .to_owned();
    assert!(policy.contains("`list` shows your members"), "{policy}");
    let turn = h
        .start_turn(
            &lead,
            &delegate(json!([
                {"action":"list"},
                {"action":"start","member":"codex-2","brief":"Rewrite the parser."},
                {"action":"start","agent":"codex","brief":"Look up the parser."},
                {"action":"start","member":"codex-2","brief":"Also this."},
                {"action":"start","member":"muse-1","brief":"Nobody."},
                {"action":"wait","heads":["h1","h2"],"mode":"all","timeoutSeconds":60}
            ])),
        )
        .await;
    h.completion(&lead, &turn).await;
    let results = h.results();
    let listed: Value = serde_json::from_str(&results[0].1).unwrap();
    assert_eq!(
        listed["members"],
        json!([{"member": "codex-1", "agent": "codex", "model": "fixture", "effort": "low"},
               {"member": "codex-2", "agent": "codex", "model": "fixture-deep", "effort": "high"}]),
        "{listed:#}"
    );
    assert_eq!(parsed(&results[1].1)["member"], "codex-2");
    // The Agent's first free member: codex-2 is at work.
    assert_eq!(parsed(&results[2].1)["member"], "codex-1");
    assert!(
        results[3].2 && results[3].1.contains("codex-2 is working on h1"),
        "{results:?}"
    );
    assert!(
        results[4].2 && results[4].1.contains("There is no member muse-1"),
        "{results:?}"
    );
    let turns = h.lines("codex-turns.jsonl");
    let brief = |words: &str| {
        turns
            .iter()
            .find(|turn| turn["text"].as_str().unwrap().starts_with(words))
            .cloned()
            .unwrap_or_else(|| panic!("{words}: {turns:?}"))
    };
    assert_eq!(brief("Rewrite")["model"], "fixture-deep");
    assert_eq!(brief("Rewrite")["effort"], "high");
    assert_eq!(brief("Look up")["model"], "fixture");
    assert_eq!(brief("Look up")["effort"], "low");
    // Each head says which member it is and what it started on.
    let heads = h.team(&lead).await["heads"].clone();
    assert_eq!(heads[0]["member"], "codex-2", "{heads:#}");
    assert_eq!(heads[0]["model"], "fixture-deep");
    assert_eq!(heads[1]["member"], "codex-1");
    assert_eq!(heads[1]["reasoningEffort"], "low");
    // A member's brief, without Synchord's footer, and its report, read when
    // the user looks at them.
    let detail = h
        .rpc(
            "team.head",
            json!({"sessionId": lead, "headSessionId": heads[1]["sessionId"]}),
        )
        .await;
    assert_eq!(detail["brief"], "Look up the parser.", "{detail:#}");
    assert_eq!(detail["report"], "Codex head report: Look up the parser.");
    let stranger = h
        .call(
            "team.head",
            json!({"sessionId": lead, "headSessionId": lead}),
        )
        .await;
    assert!(stranger.is_err(), "{stranger:?}");
    h.stop().await;
}

/// Each member starts in the permission mode the user set for it, the
/// Agent's default for a new conversation without one; the lead reads it in
/// `list` and `wait`, the head records what it started in, and a mode its
/// Agent does not have is refused with the ones it has.
#[tokio::test]
async fn a_member_starts_in_the_permission_mode_the_user_set() {
    let h = Harness::new().await;
    let team = json!({"enabled": true, "minutesPerHead": 30, "worktrees": false, "members": [
        {"agent": "codex", "permissionMode": "read-only"},
        {"agent": "codex"}
    ]});
    let lead = h.create("claude", Some(team)).await.unwrap();
    let turn = h
        .start_turn(
            &lead,
            &delegate(json!([
                {"action":"list"},
                {"action":"start","member":"codex-1","brief":"Review the parser."},
                {"action":"start","member":"codex-2","brief":"Rewrite the parser."},
                {"action":"wait","heads":["h1","h2"],"mode":"all","timeoutSeconds":60}
            ])),
        )
        .await;
    h.completion(&lead, &turn).await;
    let results = h.results();
    let listed = parsed(&results[0].1);
    assert_eq!(
        listed["members"][0]["permissions"], "Ask for approval",
        "{listed:#}"
    );
    assert!(listed["members"][1].get("permissions").is_none());
    let turns = h.lines("codex-turns.jsonl");
    let brief = |words: &str| {
        turns
            .iter()
            .find(|turn| turn["text"].as_str().unwrap().starts_with(words))
            .cloned()
            .unwrap_or_else(|| panic!("{words}: {turns:?}"))
    };
    assert_eq!(brief("Review")["approvalPolicy"], "on-request");
    assert_eq!(brief("Review")["approvalsReviewer"], "user");
    assert_eq!(brief("Rewrite")["approvalPolicy"], "never");
    let heads = h.team(&lead).await["heads"].clone();
    assert_eq!(heads[0]["permissionMode"], "read-only", "{heads:#}");
    assert_eq!(heads[1]["permissionMode"], "agent-full-access");
    let waited = parsed(&results[3].1);
    let finished = waited["finished"].as_array().unwrap();
    let reviewer = finished.iter().find(|head| head["head"] == "h1").unwrap();
    assert_eq!(reviewer["permissions"], "Ask for approval", "{waited:#}");

    let refused = h
        .call(
            "team.configure",
            json!({"sessionId": lead, "settings": {"enabled": true, "minutesPerHead": 30, "worktrees": false,
                   "members": [{"agent": "codex", "permissionMode": "bypassPermissions"}]}}),
        )
        .await
        .unwrap_err();
    assert!(
        refused.contains("Codex has no permission mode bypassPermissions")
            && refused.contains("read-only"),
        "{refused}"
    );
    // A blank choice is the Agent's default.
    h.rpc(
        "team.configure",
        json!({"sessionId": lead, "settings": {"enabled": true, "minutesPerHead": 30, "worktrees": false,
               "members": [{"agent": "codex", "permissionMode": " "}]}}),
    )
    .await;
    assert_eq!(
        h.team(&lead).await["settings"]["members"],
        json!([{"agent": "codex"}])
    );
    h.stop().await;
}

/// A lead's heads are bounded by its team; nothing else caps conversations. An older desktop's retired limit of one changes neither: a head
/// starts beside its lead, and the user's next conversation opens too.
#[tokio::test]
async fn neither_heads_nor_conversations_are_capped() {
    let h = Harness::new().await;
    let mut settings = h.rpc("state.snapshot", json!({})).await["settings"].clone();
    settings["maxLiveSessions"] = json!(1);
    h.rpc("settings.update", json!({"settings": settings}))
        .await;
    let lead = h
        .create("claude", Some(team_on(&["codex"], 1)))
        .await
        .unwrap();
    let turn = h
        .start_turn(
            &lead,
            &delegate(json!([
                {"action":"start","agent":"codex","brief":"Tidy the parser."},
                {"action":"wait","heads":["h1"],"timeoutSeconds":60}
            ])),
        )
        .await;
    h.completion(&lead, &turn).await;
    let results = h.results();
    assert!(!results[0].2, "{results:?}");
    assert_eq!(h.team(&lead).await["heads"][0]["status"], "completed");
    assert!(
        h.create("codex", None).await.is_ok(),
        "the retired limit was applied"
    );
    h.stop().await;
}

/// Delegation is off by default; a conversation that cannot carry the tool
/// leads by block instead; a lead switched off keeps the tool but it refuses;
/// Agents the user did not pick and heads beyond the cap are refused.
#[tokio::test]
async fn delegation_is_off_by_default_and_refused_beyond_the_users_choice() {
    let h = Harness::new().await;
    let claude = h.create("claude", None).await.unwrap();
    let launch = h.claude_launches().pop().unwrap();
    let config: Value = serde_json::from_str(flag(&launch, "--mcp-config").unwrap()).unwrap();
    assert!(
        config["mcpServers"].get("synchord_team").is_none(),
        "{config}"
    );
    assert!(
        flag(&launch, "--append-system-prompt").is_none(),
        "{launch:?}"
    );
    assert_eq!(h.team(&claude).await["settings"]["enabled"], false);

    assert_eq!(h.team(&claude).await["leadRoute"], "tool");

    let codex = h.create("codex", None).await.unwrap();
    let thread = h.lines("codex-threads.jsonl").pop().unwrap();
    assert!(
        thread["params"]["dynamicTools"]
            .as_array()
            .is_none_or(|tools| tools.iter().all(|tool| tool["name"] != "synchord_team")),
        "{thread}"
    );
    // Codex keeps the tools its thread started with: switched on later, it
    // leads by block, and so does a Grok Build conversation.
    assert_eq!(h.team(&codex).await["leadRoute"], "block");
    let team = h
        .rpc(
            "team.configure",
            json!({"sessionId": codex, "settings": team_on(&["claude"], 1)}),
        )
        .await["team"]
        .clone();
    assert_eq!(team["settings"]["enabled"], true);
    assert!(team.get("leadUnavailable").is_none(), "{team}");
    let grok = h
        .create("grok", Some(team_on(&["codex"], 1)))
        .await
        .unwrap();
    assert_eq!(h.team(&grok).await["leadRoute"], "tool");
    let five = json!({"enabled": true, "minutesPerHead": 30, "worktrees": false,
        "members": [{"agent": "codex"}, {"agent": "codex"}, {"agent": "codex"}, {"agent": "codex"}, {"agent": "codex"}]});
    for settings in [team_on(&[], 1), five] {
        assert!(
            h.call(
                "team.configure",
                json!({"sessionId": claude, "settings": settings}),
            )
            .await
            .is_err()
        );
    }

    // Switched off, a Codex lead's tool refuses and starts nothing.
    let lead = h
        .create("codex", Some(team_on(&["claude"], 1)))
        .await
        .unwrap();
    h.rpc(
        "team.configure",
        json!({"sessionId": lead, "settings": {"enabled": false, "agents": ["claude"], "maxActive": 1}}),
    )
    .await;
    let turn = h
        .start_turn(
            &lead,
            &delegate(json!([{"action":"start","agent":"claude","brief":"Anything."}])),
        )
        .await;
    h.completion(&lead, &turn).await;
    let (_, text, error) = h.results().pop().unwrap();
    assert!(error && text.contains("Delegation is off"), "{text}");
    assert_eq!(h.team(&lead).await["heads"], json!([]));
    assert_eq!(h.team(&lead).await["leadRoute"], "tool");

    // On again: an Agent with no member is refused, and so is a second part
    // for the one member while it works.
    h.rpc(
        "team.configure",
        json!({"sessionId": lead, "settings": team_on(&["claude"], 1)}),
    )
    .await;
    let turn = h
        .start_turn(
            &lead,
            &delegate(json!([
                {"action":"start","agent":"grok","brief":"Not allowed."},
                {"action":"start","agent":"claude","brief":"HOLD until stopped."},
                {"action":"start","agent":"claude","brief":"Over the cap."}
            ])),
        )
        .await;
    h.completion(&lead, &turn).await;
    let results = h.results();
    let tail = &results[results.len() - 3..];
    assert!(
        tail[0].2
            && tail[0]
                .1
                .contains("No member of this team runs on Grok Build"),
        "{tail:?}"
    );
    assert!(!tail[1].2, "{tail:?}");
    assert!(
        tail[2].2 && tail[2].1.contains("claude-1 is working on h1"),
        "{tail:?}"
    );
    let stopped = h.rpc("team.stop", json!({"sessionId": lead})).await;
    assert_eq!(stopped["stopped"], 1, "{stopped}");
    h.team_when(&lead, |team| team["heads"][0]["status"] == "stopped")
        .await;
    h.stop().await;
}

/// Stop from the team panel ends a head's brief; the lead's wait returns it
/// as stopped. Meanwhile a conversation outside the team cannot start a turn
/// in the lead's workspace, while the lead and its head run together.
#[tokio::test]
async fn stopping_a_head_ends_its_brief_and_the_team_shares_the_workspace_alone() {
    let h = Harness::new().await;
    let lead = h
        .create("claude", Some(team_on(&["codex"], 2)))
        .await
        .unwrap();
    let other = h.create("codex", None).await.unwrap();
    let turn = h
        .start_turn(
            &lead,
            &delegate(json!([
                {"action":"start","agent":"codex","title":"Slow","brief":"HOLD until stopped."},
                {"action":"wait","mode":"all","timeoutSeconds":60}
            ])),
        )
        .await;
    let team = h
        .team_when(&lead, |team| team["heads"][0]["status"] == "running")
        .await;
    assert_eq!(team["heads"][0]["live"], true);
    let refused = h
        .call(
            "turn.start",
            json!({"sessionId": other, "prompt": "Also working here"}),
        )
        .await
        .unwrap_err();
    assert!(
        refused.contains("already running in this workspace"),
        "{refused}"
    );

    let stopped = h
        .rpc(
            "team.stop",
            json!({"sessionId": lead, "headSessionId": team["heads"][0]["sessionId"]}),
        )
        .await;
    assert_eq!(stopped["stopped"], 1, "{stopped}");
    let completed = h.completion(&lead, &turn).await;
    assert_eq!(completed["status"], "completed", "{completed}");
    let (_, text, error) = h.results().pop().unwrap();
    assert!(!error, "{text}");
    let waited = parsed(&text);
    assert_eq!(waited["finished"][0]["status"], "stopped", "{waited}");
    assert_eq!(
        waited["finished"][0]["detail"],
        "Stopped from the team panel."
    );
    // The lead can stop a head too.
    let turn = h
        .start_turn(
            &lead,
            &delegate(json!([
                {"action":"start","agent":"codex","title":"Slow again","brief":"HOLD until stopped."},
                {"action":"stop","head":"h2"},
                {"action":"wait","heads":["h2"],"timeoutSeconds":60}
            ])),
        )
        .await;
    h.completion(&lead, &turn).await;
    let (_, text, _) = h.results().pop().unwrap();
    let waited = parsed(&text);
    assert_eq!(waited["finished"][0]["status"], "stopped", "{waited}");
    assert_eq!(waited["finished"][0]["detail"], "Stopped by the leader.");
    // The workspace is free again for everyone.
    let turn = h.start_turn(&other, "Now it is my turn").await;
    h.completion(&other, &turn).await;
    h.stop().await;
}

/// The team outlives the service: links and finished heads remain, a head
/// that was running is interrupted, and the reopened lead loads its tool.
#[tokio::test]
async fn the_team_survives_a_restart_and_a_running_head_is_interrupted() {
    let h = Harness::new().await;
    let lead = h
        .create("claude", Some(team_on(&["codex"], 2)))
        .await
        .unwrap();
    let turn = h
        .start_turn(
            &lead,
            &delegate(json!([
                {"action":"start","agent":"codex","title":"Quick","brief":"Rename a variable."},
                {"action":"wait","heads":["h1"],"timeoutSeconds":60},
                {"action":"start","agent":"codex","title":"Slow","brief":"HOLD until stopped."}
            ])),
        )
        .await;
    h.completion(&lead, &turn).await;
    h.team_when(&lead, |team| team["heads"][1]["status"] == "running")
        .await;
    let launches_before = h.claude_launches().len();

    let h = h.restart().await;
    let team = h.team(&lead).await;
    assert_eq!(team["settings"]["enabled"], true);
    assert_eq!(team["heads"][0]["status"], "completed", "{team}");
    assert_eq!(team["heads"][1]["status"], "interrupted", "{team}");
    assert!(team["heads"][1]["detail"].as_str().is_some());
    assert!(
        team["heads"]
            .as_array()
            .unwrap()
            .iter()
            .all(|head| head["live"] == false)
    );
    let state = h.rpc("state.snapshot", json!({})).await;
    let linked = state["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|session| session["teamLead"]["leadSessionId"] == lead)
        .count();
    assert_eq!(linked, 2);

    h.rpc("session.open", json!({"sessionId": lead})).await;
    let launch = h.claude_launches().pop().unwrap();
    assert_eq!(h.claude_launches().len(), launches_before + 1);
    assert!(flag(&launch, "--resume").is_some(), "{launch:?}");
    let config: Value = serde_json::from_str(flag(&launch, "--mcp-config").unwrap()).unwrap();
    assert!(
        config["mcpServers"].get("synchord_team").is_some(),
        "{config}"
    );
    let turn = h
        .start_turn(&lead, &delegate(json!([{"action":"list"}])))
        .await;
    h.completion(&lead, &turn).await;
    let (_, text, _) = h.results().pop().unwrap();
    let list = parsed(&text);
    assert_eq!(list["heads"][1]["status"], "interrupted", "{list}");
    h.stop().await;
}

/// Switching delegation on for an idle Claude Code conversation restarts its
/// process on the same native conversation, with the team server; during a
/// turn it is refused.
#[tokio::test]
async fn switching_delegation_on_restarts_an_idle_claude_conversation_in_place() {
    let h = Harness::new().await;
    let lead = h.create("claude", None).await.unwrap();
    let first = h.claude_launches().pop().unwrap();
    let native = flag(&first, "--session-id").unwrap().to_owned();

    let turn = h.start_turn(&lead, "HOLD while working").await;
    let refused = h
        .call(
            "team.configure",
            json!({"sessionId": lead, "settings": team_on(&["codex"], 1)}),
        )
        .await
        .unwrap_err();
    assert!(refused.contains("wait for the current turn"), "{refused}");
    h.rpc("turn.cancel", json!({"sessionId": lead, "turnId": turn}))
        .await;
    h.completion(&lead, &turn).await;

    let team = h
        .rpc(
            "team.configure",
            json!({"sessionId": lead, "settings": team_on(&["codex"], 1)}),
        )
        .await["team"]
        .clone();
    assert!(team.get("leadUnavailable").is_none(), "{team}");
    let launches = h.claude_launches();
    assert_eq!(launches.len(), 2, "{launches:?}");
    let second = &launches[1];
    assert_eq!(flag(second, "--resume"), Some(native.as_str()));
    let config: Value = serde_json::from_str(flag(second, "--mcp-config").unwrap()).unwrap();
    assert!(
        config["mcpServers"].get("synchord_team").is_some(),
        "{config}"
    );
    // The new process's journal continues after what closing the old one
    // wrote, rather than reusing its sequence numbers: the last task record
    // is the new process observing, not the old one stopping.
    let events = h.events(&lead).await;
    let seqs = events
        .iter()
        .map(|event| event["seq"].as_u64().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(seqs, (1..=seqs.len() as u64).collect::<Vec<_>>());
    let tasks = events
        .iter()
        .rev()
        .find(|event| event["event"]["type"] == "tasks_changed")
        .unwrap();
    assert_eq!(tasks["event"]["tasks"]["observing"], true, "{tasks}");

    let turn = h
        .start_turn(
            &lead,
            &delegate(json!([
                {"action":"start","agent":"codex","brief":"Add a test."},
                {"action":"wait","timeoutSeconds":60}
            ])),
        )
        .await;
    h.completion(&lead, &turn).await;
    let (_, text, _) = h.results().pop().unwrap();
    assert_eq!(
        parsed(&text)["finished"][0]["report"],
        "Codex head report: Add a test."
    );
    // Switching off restarts nothing.
    h.rpc(
        "team.configure",
        json!({"sessionId": lead, "settings": {"enabled": false, "agents": ["codex"], "maxActive": 1}}),
    )
    .await;
    assert_eq!(h.claude_launches().len(), 2);
    h.stop().await;
}

/// A head's budget: near its end a head that takes a message into its turn is
/// told to wrap up and reports; one that goes on is stopped at the end, and
/// its report says why.
#[tokio::test]
async fn a_heads_budget_asks_it_to_wrap_up_then_stops_it() {
    // A budget minute lasts 3 s here: the reminder comes at 2.4 s, three of
    // the service's 200 ms checks before the stop.
    let h = Harness::with_env(&[("SYNCHORD_TEAM_MINUTE_MS", "3000")]).await;
    let lead = h
        .create(
            "claude",
            Some(
                json!({"enabled": true, "agents": ["codex"], "maxActive": 2, "minutesPerHead": 1}),
            ),
        )
        .await
        .unwrap();
    let turn = h
        .start_turn(
            &lead,
            &delegate(json!([
                {"action":"start","agent":"codex","title":"Listens","brief":"HOLD until told to wrap up."},
                {"action":"start","agent":"codex","title":"Goes on","brief":"HOLD and DEAF to reminders."},
                {"action":"wait","mode":"all","timeoutSeconds":60}
            ])),
        )
        .await;
    h.completion(&lead, &turn).await;
    let (_, text, _) = h.results().pop().unwrap();
    let waited = parsed(&text);
    let finished = waited["finished"].as_array().unwrap();
    assert_eq!(finished[0]["status"], "completed", "{waited}");
    assert_eq!(
        finished[0]["report"],
        "Codex head report: wrapped up when told to."
    );
    assert!(finished[0].get("detail").is_none(), "{waited}");
    assert_eq!(finished[1]["status"], "stopped", "{waited}");
    assert_eq!(
        finished[1]["detail"],
        "Stopped: its 1-minute budget ran out."
    );
    // The reminder is part of each head's own conversation.
    let steers = h.lines("codex-steers.jsonl");
    assert_eq!(steers.len(), 2, "{steers:?}");
    assert!(
        steers
            .iter()
            .all(|steer| steer["text"].as_str().unwrap().contains("time budget"))
    );
    let team = h.team(&lead).await;
    let steered = h
        .events(&team["heads"][0]["sessionId"])
        .await
        .into_iter()
        .filter(|event| event["event"]["type"] == "turn_steered")
        .count();
    assert_eq!(steered, 1);
    h.stop().await;
}

/// A lead without Synchord's tool: its user's message carries the team
/// note once, its reply's hydra block starts heads, an entry it may not start
/// is reported, and the reports come back as a turn Synchord begins in it
/// once the user's queued message has gone first. Switched off, it is told.
#[tokio::test]
async fn a_lead_without_the_tool_delegates_in_a_block_and_gets_the_reports_as_a_turn() {
    let h = Harness::new().await;
    let lead = codex_block_lead(&h, team_on(&["codex"], 2)).await;
    assert_eq!(h.team(&lead).await["leadRoute"], "block");
    h.rpc(
        "turn.enqueue",
        json!({"sessionId": lead, "prompt": "Queued by the user."}),
    )
    .await;
    let turn = h.start_turn(&lead, "Please delegate by block.").await;
    h.completion(&lead, &turn).await;
    let prompts = block_lead_prompts(&h);
    let first = prompts[0]["text"].as_str().unwrap();
    assert!(
        first.starts_with("Please delegate by block.\n\n---\nSynchord team:"),
        "{first}"
    );
    // Two at once before members became two Codex members.
    assert!(
        first.contains("Your members: codex-1 (Codex), codex-2 (Codex)."),
        "{first}"
    );
    assert!(first.contains("```hydra"), "{first}");

    // The head finishes, but the user's queued message goes first.
    // Nothing is published while the reports turn stays behind that message,
    // so the wait is its chance to start ahead of it.
    h.team_when(&lead, |team| team["heads"][0]["status"] == "completed")
        .await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let started = |events: Vec<Value>| {
        events
            .into_iter()
            .filter(|event| event["event"]["type"] == "turn_started")
            .collect::<Vec<_>>()
    };
    assert_eq!(started(h.events(&lead).await).len(), 1);
    let queued = h
        .rpc("turn.startNextQueued", json!({"sessionId": lead}))
        .await["turnId"]
        .clone();
    h.completion(&lead, &queued).await;
    // Told in full once: the queued message carries a reminder.
    let queued = block_lead_prompts(&h)[1]["text"].clone();
    let queued = queued.as_str().unwrap();
    assert!(
        queued.starts_with("Queued by the user.\n\n---\nSynchord team: still on"),
        "{queued}"
    );
    assert!(!queued.contains("```hydra"), "{queued}");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let reports = loop {
        let turns = started(h.events(&lead).await);
        if turns.len() >= 3 {
            break turns[2].clone();
        }
        assert!(tokio::time::Instant::now() < deadline, "no reports turn");
        tokio::task::yield_now().await;
    };
    assert_eq!(
        reports["event"]["origin"],
        json!({"type": "team", "heads": ["h1"]})
    );
    let prompt = reports["event"]["prompt"].as_str().unwrap();
    assert!(
        prompt.starts_with("Reports from your heads, sent by Synchord:"),
        "{prompt}"
    );
    assert!(
        prompt.contains("## h1 · Codex · Parser — completed"),
        "{prompt}"
    );
    assert!(
        prompt.contains("Codex head report: Fix the parser."),
        "{prompt}"
    );
    assert!(
        prompt.contains("Not started:\n- muse \"Docs\": No member of this team runs on Muse Code"),
        "{prompt}"
    );
    let completed = h.completion(&lead, &reports["turnId"]).await;
    assert_eq!(completed["status"], "completed");
    let team = h.team(&lead).await;
    assert_eq!(team["heads"].as_array().unwrap().len(), 1);
    assert_eq!(team["heads"][0]["status"], "completed");

    // New settings are told with the next message.
    h.rpc(
        "team.configure",
        json!({"sessionId": lead, "settings": team_on(&["codex"], 1)}),
    )
    .await;
    let turn = h.start_turn(&lead, "Once more.").await;
    h.completion(&lead, &turn).await;
    let last = block_lead_prompts(&h).pop().unwrap();
    assert!(
        last["text"]
            .as_str()
            .unwrap()
            .contains("Your members: codex-1 (Codex)."),
        "{last}"
    );

    // Switched off, the lead is told, and a block in its reply starts nothing.
    h.rpc(
        "team.configure",
        json!({"sessionId": lead, "settings": {"enabled": false, "agents": ["codex"], "maxActive": 1}}),
    )
    .await;
    let turn = h.start_turn(&lead, "Delegate by block anyway.").await;
    h.completion(&lead, &turn).await;
    let last = block_lead_prompts(&h).pop().unwrap();
    assert!(
        last["text"]
            .as_str()
            .unwrap()
            .ends_with("\n\n---\nSynchord team: delegation is off now. Do not start heads; a hydra block in your reply starts nothing."),
        "{last}"
    );
    // A block sent while delegation is off must start nothing. Nothing is
    // published for that, so the wait is its chance to start a head.
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert_eq!(h.team(&lead).await["heads"].as_array().unwrap().len(), 1);
    let turn = h.start_turn(&lead, "Thanks.").await;
    h.completion(&lead, &turn).await;
    assert_eq!(block_lead_prompts(&h).last().unwrap()["text"], "Thanks.");
    h.stop().await;
}

async fn codex_block_lead(h: &Harness, settings: Value) -> Value {
    let lead = h.create("codex", None).await.unwrap();
    h.rpc(
        "team.configure",
        json!({"sessionId": lead, "settings": settings}),
    )
    .await;
    lead
}

fn block_lead_prompts(h: &Harness) -> Vec<Value> {
    let threads = h.lines("codex-threads.jsonl");
    let lead = &threads[0]["thread"];
    h.lines("codex-turns.jsonl")
        .into_iter()
        .filter(|turn| turn["thread"] == *lead)
        .collect()
}

/// Two Codex members, set as members.
fn two_codex_members() -> Value {
    json!({"enabled": true, "minutesPerHead": 30, "worktrees": false,
           "members": [{"agent": "codex"}, {"agent": "codex"}]})
}

/// The turns Synchord began in a lead with its heads' reports.
async fn reports_turns(h: &Harness, lead: &Value) -> Vec<Value> {
    h.events(lead)
        .await
        .into_iter()
        .filter(|event| {
            event["event"]["type"] == "turn_started" && event["event"]["origin"]["type"] == "team"
        })
        .collect()
}

/// A block lead's members start as each entry of its hydra block streams in,
/// not when its turn ends: the first member's brief began before the lead
/// wrote the second entry. Both are recorded against the lead's turn, and
/// their reports come back as one turn once both have finished.
#[tokio::test]
async fn a_block_leads_members_start_as_their_entries_stream_in() {
    let h = Harness::new().await;
    let lead = codex_block_lead(&h, two_codex_members()).await;
    let turn = h.start_turn(&lead, "Please use stream delegation.").await;
    h.completion(&lead, &turn).await;
    assert_eq!(
        h.lines("block-stream.jsonl"),
        [json!({"memberStartedWhileStreaming": true})]
    );
    let team = h
        .team_when(&lead, |team| {
            team["heads"].as_array().is_some_and(|heads| {
                heads.len() == 2 && heads.iter().all(|head| head["status"] == "completed")
            })
        })
        .await;
    let heads = team["heads"].as_array().unwrap();
    assert_eq!(
        (heads[0]["member"].clone(), heads[0]["title"].clone()),
        (json!("codex-1"), json!("Parser"))
    );
    assert_eq!(
        (heads[1]["member"].clone(), heads[1]["title"].clone()),
        (json!("codex-2"), json!("Docs"))
    );
    assert!(
        heads.iter().all(|head| head["leadTurnId"] == turn),
        "{team}"
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let reports = loop {
        if let Some(reports) = reports_turns(&h, &lead).await.pop() {
            break reports;
        }
        assert!(tokio::time::Instant::now() < deadline, "no reports turn");
        tokio::task::yield_now().await;
    };
    assert_eq!(
        reports["event"]["origin"],
        json!({"type": "team", "heads": ["h1", "h2"]})
    );
    h.completion(&lead, &reports["turnId"]).await;
    assert_eq!(reports_turns(&h, &lead).await.len(), 1);
    h.stop().await;
}

/// Stopped after its first entry, a block lead's turn keeps that member at
/// work and starts nothing more; the member's report still comes back.
#[tokio::test]
async fn a_block_lead_stopped_mid_reply_keeps_the_members_it_started() {
    let h = Harness::new().await;
    let lead = codex_block_lead(&h, two_codex_members()).await;
    let turn = h
        .start_turn(&lead, "Please use stream delegation, then hold.")
        .await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while h.lines("block-stream.jsonl").is_empty() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the lead never wrote"
        );
        tokio::task::yield_now().await;
    }
    assert_eq!(
        h.lines("block-stream.jsonl"),
        [json!({"memberStartedWhileStreaming": true})]
    );
    h.rpc("turn.cancel", json!({"sessionId": lead, "turnId": turn}))
        .await;
    assert_eq!(h.completion(&lead, &turn).await["status"], "cancelled");
    let team = h
        .team_when(&lead, |team| team["heads"][0]["status"] == "completed")
        .await;
    assert_eq!(team["heads"].as_array().unwrap().len(), 1, "{team}");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let reports = loop {
        if let Some(reports) = reports_turns(&h, &lead).await.pop() {
            break reports;
        }
        assert!(tokio::time::Instant::now() < deadline, "no reports turn");
        tokio::task::yield_now().await;
    };
    assert_eq!(
        reports["event"]["origin"],
        json!({"type": "team", "heads": ["h1"]})
    );
    // The half-written entry never started, and is not said to have.
    let prompt = reports["event"]["prompt"].as_str().unwrap();
    assert!(!prompt.contains("Not started"), "{prompt}");
    assert_eq!(h.team(&lead).await["heads"].as_array().unwrap().len(), 1);
    h.stop().await;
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
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// The workspace as a repository with a commit, and the lead's uncommitted
/// work on top: an edit and an untracked file.
fn repository(work: &Path) {
    git(work, &["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(work.join("lead.txt"), "committed\n").unwrap();
    std::fs::write(work.join("gone.txt"), "going\n").unwrap();
    git(work, &["add", "--all"]);
    git(work, &["commit", "--quiet", "-m", "start"]);
    std::fs::write(
        work.join("lead.txt"),
        "committed\nuncommitted by the lead\n",
    )
    .unwrap();
    std::fs::write(work.join("draft.txt"), "untracked\n").unwrap();
}

fn own_worktrees(agents: &[&str]) -> Value {
    json!({"enabled": true, "agents": agents, "maxActive": 2, "worktrees": true})
}

fn text(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

/// A head in its own worktree starts from the lead's working tree,
/// uncommitted work included; when its brief completes, its changes come
/// back into the lead's checkout, unstaged, and its report lists them. Its
/// conversation belongs to the lead's project while its Agent works in the
/// worktree; once its process has closed, the worktree is removed and the
/// conversation reopens read-only.
#[tokio::test]
async fn a_head_in_its_own_worktree_brings_its_changes_back_into_the_leads_checkout() {
    let h = Harness::new().await;
    let work = h.workspace();
    repository(&work);
    let lead = h
        .create("claude", Some(own_worktrees(&["codex"])))
        .await
        .unwrap();
    assert_eq!(h.team(&lead).await["settings"]["worktrees"], true);
    let turn = h
        .start_turn(
            &lead,
            &delegate(json!([
                {"action":"start","agent":"codex","title":"Notes","brief":"Write the notes.\nEDIT notes/new.txt :: written by the head\nEDIT draft.txt :: untracked, finished by the head\nDELETE gone.txt"},
                {"action":"wait","mode":"all","timeoutSeconds":60},
                {"action":"list"}
            ])),
        )
        .await;
    h.completion(&lead, &turn).await;
    let results = h.results();
    let waited = parsed(&results[1].1);
    let head = &waited["finished"][0];
    assert_eq!(head["status"], "completed", "{results:?}");
    let mut changed = head["mergedIntoYourCheckout"]["changed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|path| path.as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    changed.sort();
    assert_eq!(
        changed,
        ["draft.txt", "gone.txt", "notes/new.txt"],
        "{head}"
    );
    assert_eq!(head["mergedIntoYourCheckout"]["conflicts"], json!([]));
    assert_eq!(parsed(&results[2].1)["ownWorktrees"], true);

    // The head worked in a worktree of Synchord's, told so in its brief.
    let thread = h.lines("codex-threads.jsonl").pop().unwrap();
    let cwd = thread["params"]["cwd"].as_str().unwrap().to_owned();
    assert!(
        Path::new(&cwd).starts_with(h.root.path().join("state").join("team-worktrees")),
        "{cwd}"
    );
    // Its changes are in the lead's checkout, nothing staged, and the lead's
    // own uncommitted work is as it was.
    assert_eq!(text(&work.join("notes/new.txt")), "written by the head\n");
    assert_eq!(
        text(&work.join("draft.txt")),
        "untracked, finished by the head\n"
    );
    assert!(!work.join("gone.txt").exists());
    assert_eq!(
        text(&work.join("lead.txt")),
        "committed\nuncommitted by the lead\n"
    );
    assert_eq!(git(&work, &["diff", "--cached", "--name-only"]), "");

    // Its process closed, its worktree is gone.
    let team = h
        .team_when(&lead, |team| {
            team["heads"][0]["live"] == false && team["heads"][0].get("worktree").is_none()
        })
        .await;
    assert_eq!(
        team["heads"][0]["merged"]["changed"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert!(!Path::new(&cwd).exists());
    assert_eq!(
        git(&work, &["worktree", "list", "--porcelain"])
            .lines()
            .filter(|line| line.starts_with("worktree "))
            .count(),
        1
    );
    let head_id = head["conversation"].clone();
    let saved = h.rpc("state.snapshot", json!({})).await;
    let find = |id: &Value| {
        saved["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|session| &session["sessionId"] == id)
            .unwrap()
            .clone()
    };
    assert_eq!(
        find(&head_id)["workspaceRoot"],
        find(&lead)["workspaceRoot"]
    );
    assert_eq!(
        find(&head_id)["workspacePath"],
        find(&lead)["workspacePath"]
    );
    assert_eq!(saved["projects"].as_array().unwrap().len(), 1, "{saved}");
    let opened = h.rpc("session.open", json!({"sessionId": head_id})).await;
    assert!(
        opened["unavailableReason"]
            .as_str()
            .is_some_and(|reason| reason.contains("merged back")),
        "{opened}"
    );
    h.stop().await;
}

/// A head stopped by its lead keeps its worktree, unmerged, and says where;
/// reopened, it resumes there; deleting its conversation removes the
/// worktree.
#[tokio::test]
async fn a_stopped_head_keeps_its_worktree_until_its_conversation_is_deleted() {
    let h = Harness::new().await;
    let work = h.workspace();
    repository(&work);
    let lead = h
        .create("claude", Some(own_worktrees(&["codex"])))
        .await
        .unwrap();
    let turn = h
        .start_turn(
            &lead,
            &delegate(json!([
                {"action":"start","agent":"codex","title":"Half","brief":"HOLD\nEDIT wip.txt :: half done"},
                {"action":"stop","head":"h1"},
                {"action":"wait","mode":"all","timeoutSeconds":60}
            ])),
        )
        .await;
    h.completion(&lead, &turn).await;
    let waited = parsed(&h.results()[2].1);
    let head = &waited["finished"][0];
    assert_eq!(head["status"], "stopped", "{waited}");
    let worktree = head["worktree"].as_str().unwrap().to_owned();
    assert!(
        head["detail"]
            .as_str()
            .unwrap()
            .contains(&format!("they stay in its worktree at {worktree}")),
        "{head}"
    );
    assert!(head.get("mergedIntoYourCheckout").is_none());
    assert_eq!(text(&Path::new(&worktree).join("wip.txt")), "half done\n");
    assert!(!work.join("wip.txt").exists());
    h.team_when(&lead, |team| team["heads"][0]["live"] == false)
        .await;
    let opened = h
        .rpc("session.open", json!({"sessionId": head["conversation"]}))
        .await;
    // Codex resumes the thread, which keeps the worktree it started in.
    assert_eq!(opened["snapshot"]["workspacePath"], worktree.as_str());
    assert_eq!(
        h.lines("codex-threads.jsonl").pop().unwrap()["method"],
        "thread/resume"
    );
    h.rpc("session.delete", json!({"sessionId": head["conversation"]}))
        .await;
    assert!(!Path::new(&worktree).exists());
    assert_eq!(
        git(&work, &["worktree", "list", "--porcelain"])
            .lines()
            .filter(|line| line.starts_with("worktree "))
            .count(),
        1
    );
    h.stop().await;
}

/// A stopped head's kept worktree comes back into the lead's checkout when
/// the user asks (`team.merge`), even after its conversation was taken up
/// again there: its idle process closes, its changes merge as a completed
/// brief's do, the worktree goes, its detail stops saying where its changes
/// stayed, and its conversation reopens read-only. A head still working, or
/// already merged, is refused.
#[tokio::test]
async fn a_kept_worktree_is_merged_back_on_request() {
    let h = Harness::new().await;
    let work = h.workspace();
    repository(&work);
    let lead = h
        .create("claude", Some(own_worktrees(&["codex"])))
        .await
        .unwrap();
    let turn = h
        .start_turn(
            &lead,
            &delegate(json!([
                {"action":"start","agent":"codex","title":"Half","brief":"HOLD\nEDIT wip.txt :: half done\nDELETE gone.txt"},
                {"action":"start","agent":"codex","title":"Busy","brief":"HOLD"},
                {"action":"stop","head":"h1"},
                {"action":"wait","heads":["h1"],"timeoutSeconds":60}
            ])),
        )
        .await;
    h.completion(&lead, &turn).await;
    let waited = parsed(&h.results()[3].1);
    let head = &waited["finished"][0];
    assert_eq!(head["status"], "stopped", "{waited}");
    let worktree = head["worktree"].as_str().unwrap().to_owned();
    let half = head["conversation"].clone();
    let team = h
        .team_when(&lead, |team| {
            team["heads"][0]["live"] == false && team["heads"][1]["status"] == "running"
        })
        .await;
    let busy = team["heads"][1]["sessionId"].clone();
    let refused = h
        .call(
            "team.merge",
            json!({"sessionId": lead, "headSessionId": busy}),
        )
        .await
        .unwrap_err();
    assert!(refused.contains("still working"), "{refused}");

    // The user took the stopped head up again, in its worktree.
    let opened = h.rpc("session.open", json!({"sessionId": half})).await;
    assert_eq!(opened["snapshot"]["workspacePath"], worktree.as_str());
    assert_eq!(h.team(&lead).await["heads"][0]["live"], true);

    let answer = h
        .rpc(
            "team.merge",
            json!({"sessionId": lead, "headSessionId": half}),
        )
        .await;
    let mut changed = answer["merged"]["changed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|path| path.as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    changed.sort();
    assert_eq!(changed, ["gone.txt", "wip.txt"], "{answer}");
    assert_eq!(answer["merged"]["conflicts"], json!([]));
    let merged = &answer["team"]["heads"][0];
    assert_eq!(merged["status"], "stopped");
    assert_eq!(merged["live"], false, "{merged}");
    assert!(merged.get("worktree").is_none(), "{merged}");
    assert_eq!(merged["merged"]["changed"].as_array().unwrap().len(), 2);
    assert_eq!(merged["detail"], "Stopped by the leader.");
    // In the lead's checkout, nothing staged, the lead's own work as it was.
    assert_eq!(text(&work.join("wip.txt")), "half done\n");
    assert!(!work.join("gone.txt").exists());
    assert_eq!(
        text(&work.join("lead.txt")),
        "committed\nuncommitted by the lead\n"
    );
    assert_eq!(git(&work, &["diff", "--cached", "--name-only"]), "");
    assert!(!Path::new(&worktree).exists());
    let reopened = h.rpc("session.open", json!({"sessionId": half})).await;
    assert!(
        reopened["unavailableReason"]
            .as_str()
            .is_some_and(|reason| reason.contains("merged back")),
        "{reopened}"
    );
    let again = h
        .call(
            "team.merge",
            json!({"sessionId": lead, "headSessionId": half}),
        )
        .await
        .unwrap_err();
    assert!(again.contains("already merged back"), "{again}");
    h.rpc("team.stop", json!({"sessionId": lead})).await;
    h.stop().await;
}

/// A head the service's stop interrupted keeps its worktree across the
/// restart, and the user can merge it back then.
#[tokio::test]
async fn an_interrupted_heads_worktree_is_merged_back_after_a_restart() {
    let h = Harness::new().await;
    let work = h.workspace();
    repository(&work);
    let lead = h
        .create("claude", Some(own_worktrees(&["codex"])))
        .await
        .unwrap();
    let turn = h
        .start_turn(
            &lead,
            &delegate(json!([
                {"action":"start","agent":"codex","title":"Held","brief":"HOLD\nEDIT held.txt :: from before the restart"}
            ])),
        )
        .await;
    h.completion(&lead, &turn).await;
    h.team_when(&lead, |team| team["heads"][0]["status"] == "running")
        .await;

    let h = h.restart().await;
    let team = h.team(&lead).await;
    let head = &team["heads"][0];
    assert_eq!(head["status"], "interrupted", "{team}");
    assert!(
        head["detail"]
            .as_str()
            .is_some_and(|detail| detail.contains("they stay in its worktree")),
        "{head}"
    );
    assert!(!work.join("held.txt").exists());
    let answer = h
        .rpc(
            "team.merge",
            json!({"sessionId": lead, "headSessionId": head["sessionId"]}),
        )
        .await;
    assert_eq!(answer["merged"]["changed"], json!(["held.txt"]), "{answer}");
    assert_eq!(text(&work.join("held.txt")), "from before the restart\n");
    assert_eq!(
        answer["team"]["heads"][0]["detail"],
        "The Synchord service stopped while this member was working."
    );
    assert_eq!(
        git(&work, &["worktree", "list", "--porcelain"])
            .lines()
            .filter(|line| line.starts_with("worktree "))
            .count(),
        1
    );
    h.stop().await;
}

/// Heads get their own worktrees only of a Git repository with a commit.
#[tokio::test]
async fn heads_get_worktrees_only_in_a_git_repository() {
    let h = Harness::new().await;
    let refused = h
        .create("claude", Some(own_worktrees(&["codex"])))
        .await
        .unwrap_err();
    assert!(refused.contains("not in a Git repository"), "{refused}");
    let lead = h.create("claude", None).await.unwrap();
    let refused = h
        .call(
            "team.configure",
            json!({"sessionId": lead, "settings": own_worktrees(&["codex"])}),
        )
        .await
        .unwrap_err();
    assert!(refused.contains("not in a Git repository"), "{refused}");
    h.stop().await;
}

/// A head's merge back waits while another conversation's turn runs in the
/// lead's checkout, says so, and then says again what it said before: here,
/// that its time ran out, which also merges.
#[tokio::test]
async fn a_merge_back_waits_for_another_conversation_working_in_the_leads_checkout() {
    // A budget minute of five seconds: the head is stopped five seconds in.
    let h = Harness::with_env(&[("SYNCHORD_TEAM_MINUTE_MS", "5000")]).await;
    let work = h.workspace();
    repository(&work);
    let settings = json!({"enabled": true, "agents": ["codex"], "maxActive": 1, "minutesPerHead": 1, "worktrees": true});
    let lead = h.create("claude", Some(settings)).await.unwrap();
    // The lead starts a head that holds and ignores the reminder; its own
    // turn ends.
    let turn = h
        .start_turn(
            &lead,
            &delegate(json!([
                {"action":"start","agent":"codex","title":"Held","brief":"HOLD DEAF\nEDIT held.txt :: from the head"}
            ])),
        )
        .await;
    h.completion(&lead, &turn).await;
    h.team_when(&lead, |team| team["heads"][0]["status"] == "running")
        .await;
    // Another conversation works in the lead's checkout: the head is in its
    // own worktree, so nothing refuses it.
    let other = h.create("codex", None).await.unwrap();
    let other_turn = h.start_turn(&other, "HOLD").await;
    let team = h
        .team_when(&lead, |team| {
            team["heads"][0]["detail"]
                .as_str()
                .is_some_and(|detail| detail.starts_with("Waiting to merge back"))
        })
        .await;
    assert_eq!(team["heads"][0]["status"], "running");
    assert!(!work.join("held.txt").exists());
    h.rpc(
        "turn.cancel",
        json!({"sessionId": other, "turnId": other_turn}),
    )
    .await;
    let team = h
        .team_when(&lead, |team| team["heads"][0]["status"] == "stopped")
        .await;
    assert_eq!(team["heads"][0]["merged"]["changed"], json!(["held.txt"]));
    assert_eq!(
        team["heads"][0]["detail"],
        "Stopped: its 1-minute budget ran out."
    );
    assert_eq!(text(&work.join("held.txt")), "from the head\n");
    h.stop().await;
}

/// A merge whose head made an embedded Git repository leaves those files
/// unmerged: `team.merge` keeps the worktree and records `unmerged` paths
/// instead of deleting the only copy.
#[tokio::test]
async fn a_merge_with_an_embedded_repository_keeps_the_heads_worktree() {
    let h = Harness::new().await;
    let work = h.workspace();
    repository(&work);
    let lead = h
        .create("claude", Some(own_worktrees(&["codex"])))
        .await
        .unwrap();
    let turn = h
        .start_turn(
            &lead,
            &delegate(json!([
                {"action":"start","agent":"codex","title":"Vendor","brief":"HOLD\nEDIT notes.txt :: plain file"},
                {"action":"stop","head":"h1"},
                {"action":"wait","heads":["h1"],"timeoutSeconds":60}
            ])),
        )
        .await;
    h.completion(&lead, &turn).await;
    let waited = parsed(&h.results()[2].1);
    let head_id = waited["finished"][0]["conversation"].clone();
    let worktree = PathBuf::from(waited["finished"][0]["worktree"].as_str().unwrap());
    h.team_when(&lead, |team| team["heads"][0]["live"] == false)
        .await;

    let nested = worktree.join("vendor/tool");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(nested.join("tool.txt"), "the head's work\n").unwrap();
    git(&nested, &["init", "--quiet", "--initial-branch=main"]);
    git(&nested, &["add", "--all"]);
    git(&nested, &["commit", "--quiet", "-m", "tool"]);

    let answer = h
        .rpc(
            "team.merge",
            json!({"sessionId": lead, "headSessionId": head_id}),
        )
        .await;
    assert_eq!(answer["merged"]["changed"], json!(["notes.txt"]));
    assert_eq!(answer["merged"]["conflicts"], json!([]));
    assert_eq!(answer["merged"]["unmerged"], json!(["vendor/tool"]));
    assert_eq!(text(&work.join("notes.txt")), "plain file\n");
    assert!(nested.join("tool.txt").exists(), "worktree copy preserved");
    let head = &answer["team"]["heads"][0];
    assert_eq!(head["worktree"], worktree.to_string_lossy().as_ref());
    assert!(
        head["detail"]
            .as_str()
            .is_some_and(|d| d.contains("not written to your checkout: vendor/tool")),
        "{head}"
    );

    // Once the nested .git folder is removed, merging again brings the file in
    // and removes the worktree.
    std::fs::remove_dir_all(nested.join(".git")).unwrap();
    let second = h
        .rpc(
            "team.merge",
            json!({"sessionId": lead, "headSessionId": head_id}),
        )
        .await;
    assert_eq!(second["merged"]["changed"], json!(["vendor/tool/tool.txt"]));
    assert_eq!(second["merged"]["unmerged"], json!([]));
    assert_eq!(
        text(&work.join("vendor/tool/tool.txt")),
        "the head's work\n"
    );
    assert!(second["team"]["heads"][0].get("worktree").is_none());
    assert!(!worktree.exists());
    h.stop().await;
}
