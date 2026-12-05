//! Forking through production dispatch, adapters and the durable store,
//! against owned Codex, Muse and Grok peers that run no model.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    rpc: RpcClient,
    session: Value,
}
impl Harness {
    async fn new(agent: &str, environment: &[(&str, &str)]) -> Self {
        Self::with_launch_options(agent, environment, json!({})).await
    }

    async fn with_launch_options(
        agent: &str,
        environment: &[(&str, &str)],
        options: Value,
    ) -> Self {
        let root = tempfile::tempdir().unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
        command
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("SYNCHORD_STATE_DIR", root.path().join("state"));
        for (name, value) in environment {
            command.env(name, value);
        }
        for (kind, filename) in [
            ("CODEX", "codex"),
            ("CLAUDE", "claude"),
            ("GROK", "grok"),
            ("MUSE", "muse"),
            ("ANTIGRAVITY", "agy"),
        ] {
            let path = root.path().join(filename);
            std::fs::write(&path, include_str!("fixtures/session-fork.py")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            command.env(format!("SYNCHORD_{kind}_PATH"), path);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (rpc, mut inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        tokio::spawn(async move { while inbox.recv().await.is_some() {} });
        let mut h = Self {
            root,
            child,
            rpc,
            session: Value::Null,
        };
        let transport = match agent {
            "grok" => "acp",
            "muse" => "msp",
            _ => "native",
        };
        let mut params = json!({"agent":agent,"workspacePath":h.root.path(),"transport":transport});
        params
            .as_object_mut()
            .unwrap()
            .extend(options.as_object().unwrap().clone());
        let created = h.call("session.create", params).await;
        h.session = created["snapshot"]["sessionId"].clone();
        h
    }
    async fn try_call(&self, method: &str, params: Value) -> Result<Value, String> {
        timeout(Duration::from_secs(20), self.rpc.call(method, params))
            .await
            .unwrap()
            .map_err(|error| error.to_string())
    }
    async fn call(&self, method: &str, params: Value) -> Value {
        self.try_call(method, params).await.unwrap()
    }
    /// Start a turn and wait until the conversation is idle again.
    async fn turn(&self, prompt: &str) -> Value {
        self.turn_in(&self.session, prompt).await
    }
    async fn turn_in(&self, session: &Value, prompt: &str) -> Value {
        let started = self
            .call("turn.start", json!({"sessionId":session,"prompt":prompt}))
            .await;
        timeout(Duration::from_secs(5), async {
            loop {
                let snapshot = self
                    .call("session.snapshot", json!({"sessionId":session}))
                    .await;
                if snapshot["runtime"] == "ready" {
                    break;
                }
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        started["turnId"].clone()
    }
    async fn events(&self, session: &Value) -> Vec<Value> {
        self.call("session.events", json!({"sessionId":session,"afterSeq":0}))
            .await["events"]
            .as_array()
            .unwrap()
            .clone()
    }
    /// The process that answered each call of `method`, in order.
    fn pids(&self, method: &str) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|call| call["request"]["method"] == method)
            .map(|call| call["pid"].clone())
            .collect()
    }
    /// The command lines Claude stand-ins were started with, in order.
    fn claude_launches(&self) -> Vec<Vec<String>> {
        std::fs::read_to_string(self.root.path().join("calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|call| call["agent"] == "claude")
            .filter_map(|call| {
                Some(
                    call.get("argv")?
                        .as_array()?
                        .iter()
                        .map(|arg| arg.as_str().unwrap().to_owned())
                        .collect(),
                )
            })
            .collect()
    }
    fn calls(&self, method: &str) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|call| call["request"]["method"] == method)
            .map(|call| call["request"]["params"].clone())
            .collect()
    }
    async fn stop(mut self) {
        self.call("agentd.shutdown", json!({})).await;
        timeout(Duration::from_secs(5), self.child.wait())
            .await
            .unwrap()
            .unwrap();
    }
}

fn prompts(events: &[Value]) -> Vec<String> {
    events
        .iter()
        .filter(|event| event["event"]["type"] == "turn_started")
        .map(|event| event["event"]["prompt"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn a_codex_fork_announced_before_its_reply_is_not_adopted_as_a_subagent() {
    let h = Harness::new("codex", &[("EARLY_FORK_NOTIFICATION", "1")]).await;
    h.turn("source message").await;
    let forked = h
        .call("session.fork", json!({"sessionId": h.session}))
        .await["session"]
        .clone();
    let opened = h
        .call(
            "session.open",
            json!({"sessionId": forked["sessionId"], "allowReplacement": false}),
        )
        .await;
    assert_eq!(opened["nativeResumed"], true);
    assert_ne!(forked["sessionId"], h.session);
    assert!(
        h.calls("thread/resume")
            .iter()
            .any(|params| params["threadId"] == "forked-thread")
    );
    h.stop().await;
}

#[tokio::test]
async fn codex_appended_prompt_stays_with_the_source_and_the_fork() {
    let prompt = "--Use the original words.\n保留换行。";
    let h = Harness::with_launch_options("codex", &[], json!({"appendSystemPrompt":prompt})).await;
    assert_eq!(h.calls("thread/start")[0]["developerInstructions"], prompt);
    h.turn("source message").await;
    h.call("session.close", json!({"sessionId":h.session}))
        .await;
    h.call("session.open", json!({"sessionId":h.session})).await;
    assert!(h.calls("thread/resume").iter().any(|params| {
        params["threadId"] == "source-thread" && params["developerInstructions"] == prompt
    }));

    let fork = h.call("session.fork", json!({"sessionId":h.session})).await;
    assert_eq!(h.calls("thread/fork")[0]["developerInstructions"], prompt);
    h.call(
        "session.open",
        json!({"sessionId":fork["session"]["sessionId"]}),
    )
    .await;
    assert!(h.calls("thread/resume").iter().any(|params| {
        params["threadId"] == "forked-thread" && params["developerInstructions"] == prompt
    }));
    h.stop().await;
}

#[tokio::test]
async fn codex_forks_through_the_turn_it_recorded_and_the_fork_resumes_its_own_thread() {
    let h = Harness::new("codex", &[]).await;
    h.call(
        "session.update",
        json!({"sessionId":h.session,"title":"Release plan"}),
    )
    .await;
    let first = h.turn("first").await;
    let second = h.turn("second").await;
    // Every turn carries its Synchord id, which Codex keeps as `clientId`.
    let started = h.calls("turn/start");
    assert_eq!(started[0]["clientUserMessageId"], first);
    assert_eq!(started[1]["clientUserMessageId"], second);

    let forked = h
        .call(
            "session.fork",
            json!({"sessionId":h.session,"turnId":first}),
        )
        .await["session"]
        .clone();
    assert_eq!(forked["agent"], "codex");
    assert_eq!(forked["title"], "Release plan (fork)");
    assert_eq!(forked["workspacePath"], json!(h.root.path()));
    assert_eq!(h.calls("thread/fork")[0]["lastTurnId"], "native-1");
    assert!(
        h.calls("thread/fork")[0]
            .get("developerInstructions")
            .is_none()
    );
    assert_eq!(prompts(&h.events(&forked["sessionId"]).await), ["first"]);
    // The source keeps everything.
    assert_eq!(prompts(&h.events(&h.session).await), ["first", "second"]);

    // The whole conversation forks without a cut, and the fork opens on the
    // branch Codex reported.
    let whole = h.call("session.fork", json!({"sessionId":h.session})).await["session"].clone();
    assert!(h.calls("thread/fork")[1].get("lastTurnId").is_none());
    assert_eq!(
        prompts(&h.events(&whole["sessionId"]).await),
        ["first", "second"]
    );
    h.call(
        "session.open",
        json!({"sessionId":forked["sessionId"],"allowReplacement":false}),
    )
    .await;
    assert!(
        h.calls("thread/resume")
            .iter()
            .any(|params| params["threadId"] == "forked-thread")
    );
    h.stop().await;
}

#[tokio::test]
async fn muse_falls_back_to_the_latest_turn_it_completed() {
    let h = Harness::new("muse", &[]).await;
    let first = h.turn("first").await;
    let failed = h.turn("fail").await;
    let forked = h
        .call(
            "session.fork",
            json!({"sessionId":h.session,"turnId":failed}),
        )
        .await["session"]
        .clone();
    let cuts: Vec<_> = h
        .calls("session/fork")
        .iter()
        .map(|params| params["cutPoint"]["lastTurnId"].clone())
        .collect();
    // The failed turn is refused as a boundary, then the completed one is cut.
    assert_eq!(cuts, [failed.clone(), first]);
    // Taken in a throwaway host: a fork taken in the source's own host stays
    // leased there, and the new conversation could not open it.
    let source_host = h.pids("session/start")[0].clone();
    assert!(h.pids("session/fork").iter().all(|pid| *pid != source_host));
    // The copy shows the history through the selected turn.
    assert_eq!(
        prompts(&h.events(&forked["sessionId"]).await),
        ["first", "fail"]
    );
    h.call(
        "session.open",
        json!({"sessionId":forked["sessionId"],"allowReplacement":false}),
    )
    .await;
    assert!(
        h.calls("session/resume")
            .iter()
            .any(|params| params["sessionId"] == "forked-session")
    );
    h.stop().await;
}

#[tokio::test]
async fn grok_cuts_at_its_own_prompt_index_and_skips_turns_synchord_answered() {
    let h = Harness::new("grok", &[]).await;
    h.turn("alpha").await;
    // Answered by Synchord from `_x.ai/session/info`; never a Grok prompt.
    h.turn("/context").await;
    let beta = h.turn("beta").await;
    let forked = h
        .call("session.fork", json!({"sessionId":h.session,"turnId":beta}))
        .await["session"]
        .clone();
    let fork = &h.calls("_x.ai/session/fork")[0];
    assert_eq!(fork["targetPromptIndex"], 1);
    assert_eq!(fork["sourceCwd"], fork["newCwd"]);
    assert_eq!(
        prompts(&h.events(&forked["sessionId"]).await),
        ["alpha", "/context", "beta"]
    );
    h.stop().await;
}

#[tokio::test]
async fn grok_refuses_a_cut_its_prompt_history_does_not_confirm() {
    let h = Harness::new("grok", &[("GROK_MISMATCH", "1")]).await;
    let alpha = h.turn("alpha").await;
    let error = h
        .try_call(
            "session.fork",
            json!({"sessionId":h.session,"turnId":alpha}),
        )
        .await
        .unwrap_err();
    assert!(error.contains("does not line up"), "{error}");
    assert!(h.calls("_x.ai/session/fork").is_empty());
    h.stop().await;
}

#[tokio::test]
async fn forks_are_refused_while_running_for_unsupported_agents_and_as_prompts() {
    let running = Harness::new("codex", &[("HOLD_TURN", "1")]).await;
    running
        .call(
            "turn.start",
            json!({"sessionId":running.session,"prompt":"long"}),
        )
        .await;
    let error = running
        .try_call("session.fork", json!({"sessionId":running.session}))
        .await
        .unwrap_err();
    assert!(error.contains("current turn"), "{error}");
    assert!(running.calls("thread/fork").is_empty());
    running.stop().await;

    let h = Harness::new("codex", &[]).await;
    h.turn("first").await;
    let error = h
        .try_call(
            "turn.start",
            json!({"sessionId":h.session,"prompt":"/fork"}),
        )
        .await
        .unwrap_err();
    assert!(error.contains("not a prompt"), "{error}");
    let error = h
        .try_call(
            "session.fork",
            json!({"sessionId":h.session,"turnId":synchord_protocol::TurnId::new()}),
        )
        .await
        .unwrap_err();
    assert!(error.contains("not part of this conversation"), "{error}");
    h.stop().await;
}

fn after(argv: &[String], flag: &str) -> Option<String> {
    argv.iter()
        .position(|arg| arg == flag)
        .and_then(|index| argv.get(index + 1).cloned())
}

/// A fork's copied turns show the pictures they were sent: the files go with
/// the transcript, under the ids its record names.
#[tokio::test]
async fn a_fork_keeps_the_pictures_its_turns_were_sent() {
    // One-pixel PNG.
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aEVEAAAAASUVORK5CYII=";
    let h = Harness::new("claude", &[]).await;
    let turn = h
        .call(
            "turn.start",
            json!({"sessionId":h.session,"prompt":"look at this","attachments":[
                {"type":"image","name":"dot.png","media_type":"image/png","data_base64":PNG},
            ]}),
        )
        .await["turnId"]
        .clone();
    timeout(Duration::from_secs(5), async {
        while h
            .call("session.snapshot", json!({"sessionId":h.session}))
            .await["runtime"]
            != "ready"
        {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let picture = |events: Vec<Value>| {
        events
            .iter()
            .find(|event| event["event"]["type"] == "turn_started")
            .expect("the turn's start")["event"]["attachments"][0]["image"]
            .clone()
    };
    let sent = picture(h.events(&h.session).await);
    assert_eq!(sent["type"], "stored", "{sent}");

    let forked = h
        .call("session.fork", json!({"sessionId":h.session,"turnId":turn}))
        .await["session"]["sessionId"]
        .clone();
    let copied = picture(h.events(&forked).await);
    assert_eq!(copied, sent);
    let read = |session: Value| {
        let h = &h;
        let image = copied["imageId"].clone();
        async move {
            h.try_call(
                "session.readToolImage",
                json!({"sessionId":session,"imageId":image}),
            )
            .await
        }
    };
    assert_eq!(read(forked.clone()).await.unwrap()["dataBase64"], PNG);
    // Each keeps its own copy: the source's stays when the fork is deleted.
    h.call("session.delete", json!({"sessionId":forked})).await;
    assert_eq!(read(h.session.clone()).await.unwrap()["dataBase64"], PNG);
    h.stop().await;
}

#[tokio::test]
async fn claude_forks_with_its_first_message_and_then_resumes_as_itself() {
    let prompt = "--A literal first line\nA second line.";
    let options = json!({"toolRestrictions":{"allowTools":[],"disallowTools":["Bash"]}, "appendSystemPrompt":prompt});
    let h = Harness::with_launch_options("claude", &[], options.clone()).await;
    assert_eq!(
        h.call("session.launchOptions", json!({"sessionId":h.session}))
            .await,
        options
    );
    let first = h.turn("first").await;
    h.turn("second").await;
    let source = after(&h.claude_launches()[0], "--session-id").unwrap();
    let transcript = h
        .root
        .path()
        .join(".claude/projects/fixture-project")
        .join(format!("{source}.jsonl"));
    // The source's first answer: the entry before the second prompt.
    let answer = std::fs::read_to_string(&transcript)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|entry| entry["parentUuid"] == first)
        .unwrap()["uuid"]
        .clone();

    let forked = h
        .call(
            "session.fork",
            json!({"sessionId":h.session,"turnId":first}),
        )
        .await["session"]
        .clone();
    assert_eq!(prompts(&h.events(&forked["sessionId"]).await), ["first"]);
    assert_eq!(
        h.call(
            "session.launchOptions",
            json!({"sessionId":forked["sessionId"]})
        )
        .await,
        options
    );
    h.call(
        "session.open",
        json!({"sessionId":forked["sessionId"],"allowReplacement":false}),
    )
    .await;
    let launch = h.claude_launches().last().unwrap().clone();
    assert!(launch.contains(&"--fork-session".to_owned()), "{launch:?}");
    assert_eq!(after(&launch, "--resume"), Some(source.clone()));
    assert_eq!(
        after(&launch, "--resume-session-at").as_deref(),
        answer.as_str()
    );
    let fork = after(&launch, "--session-id").unwrap();
    assert_ne!(fork, source);

    // The first message writes the fork, with only the kept history.
    h.turn_in(&forked["sessionId"], "third").await;
    let written: Vec<Value> =
        std::fs::read_to_string(transcript.with_file_name(format!("{fork}.jsonl")))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
    let said: Vec<_> = written
        .iter()
        .filter(|entry| entry["type"] == "user")
        .map(|entry| entry["message"]["content"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(said, ["first", "third"]);

    // From then on it resumes as itself.
    h.call("session.close", json!({"sessionId":forked["sessionId"]}))
        .await;
    h.call(
        "session.open",
        json!({"sessionId":forked["sessionId"],"allowReplacement":false}),
    )
    .await;
    let launch = h.claude_launches().last().unwrap().clone();
    assert!(!launch.contains(&"--fork-session".to_owned()), "{launch:?}");
    assert_eq!(after(&launch, "--resume"), Some(fork));
    for launch in h.claude_launches() {
        assert!(
            launch.contains(&format!("--append-system-prompt={prompt}")),
            "{launch:?}"
        );
    }
    h.stop().await;
}

/// Finding 2. Until its first message a Claude Code fork has
/// no transcript of its own: every launch reads its source's (`--resume
/// <source> --fork-session`). Nothing keeps that source in Claude Code's
/// history meanwhile: History deletes it like any other conversation, and
/// the fork can then no longer start (Claude Code 2.1.329 answers "No
/// conversation found with session ID" and exits).
#[tokio::test]
async fn a_claude_fork_not_yet_written_survives_deleting_its_source_from_claude_codes_history() {
    let h = Harness::new("claude", &[]).await;
    let first = h.turn("first").await;
    h.turn("second").await;
    let source = after(&h.claude_launches()[0], "--session-id").unwrap();
    let project = h.root.path().join(".claude/projects/fixture-project");
    let forked = h
        .call(
            "session.fork",
            json!({"sessionId":h.session,"turnId":first}),
        )
        .await["session"]
        .clone();
    // The fork has had no message, so Claude Code has written nothing for it.
    // History closes a conversation open here, then deletes its transcript
    // from Claude Code's own history.
    h.call("session.close", json!({"sessionId":h.session}))
        .await;
    let deleted = h
        .try_call(
            "nativeHistory.delete",
            json!({
                "identity":{"agent":"claude","transport":"native","nativeSessionId":source},
                "nativeClientsClosed":true,
            }),
        )
        .await;
    // Whatever that answered, the fork still takes its first message with the
    // history it was forked with.
    let continued: Result<(), String> = async {
        h.try_call(
            "session.open",
            json!({"sessionId":forked["sessionId"],"allowReplacement":false}),
        )
        .await?;
        h.try_call(
            "turn.start",
            json!({"sessionId":forked["sessionId"],"prompt":"third"}),
        )
        .await?;
        timeout(Duration::from_secs(5), async {
            loop {
                let snapshot = h
                    .try_call("session.snapshot", json!({"sessionId":forked["sessionId"]}))
                    .await?;
                if snapshot["runtime"] == "ready" {
                    return Ok(());
                }
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .map_err(|_| "the fork did not become ready".to_owned())?
    }
    .await;
    let fork = h
        .claude_launches()
        .last()
        .and_then(|launch| after(launch, "--session-id"))
        .unwrap_or_default();
    let said: Vec<String> = std::fs::read_to_string(project.join(format!("{fork}.jsonl")))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|entry| entry["type"] == "user")
        .filter_map(|entry| entry["message"]["content"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(
        said,
        ["first", "third"],
        "deleting the source from Claude Code's history answered {deleted:?}; its unwritten fork then: {continued:?}"
    );
    h.stop().await;
}

#[tokio::test]
async fn deleting_a_claude_source_is_refused_and_claimed_until_its_unwritten_forks_write_or_are_deleted()
 {
    let h = Harness::new("claude", &[]).await;
    let first = h.turn("first").await;
    h.turn("second").await;
    let source = after(&h.claude_launches()[0], "--session-id").unwrap();
    let project = h.root.path().join(".claude/projects/fixture-project");
    let source_path = project.join(format!("{source}.jsonl"));

    let fork_a = h
        .call(
            "session.fork",
            json!({"sessionId": h.session, "turnId": first}),
        )
        .await["session"]
        .clone();
    let fork_b = h
        .call(
            "session.fork",
            json!({"sessionId": h.session, "turnId": first}),
        )
        .await["session"]
        .clone();
    let fork_a_id = fork_a["sessionId"].as_str().unwrap().to_owned();
    let fork_b_id = fork_b["sessionId"].as_str().unwrap().to_owned();

    // Delete the original conversation from Synchord, and mark its transcript
    // with Claude Code's headless entrypoint (`sdk-cli`) as real launches do.
    h.call("session.close", json!({"sessionId": h.session}))
        .await;
    h.call("session.delete", json!({"sessionId": h.session}))
        .await;
    let stamped: String = std::fs::read_to_string(&source_path)
        .unwrap()
        .lines()
        .map(|line| {
            let mut entry: Value = serde_json::from_str(line).unwrap();
            entry["entrypoint"] = json!("sdk-cli");
            format!("{entry}\n")
        })
        .collect();
    std::fs::write(&source_path, stamped).unwrap();

    // Even with the source deleted from Synchord, the unwritten forks keep its
    // native id claimed so it is not hidden as another program's.
    let listed = h
        .call("nativeHistory.list", json!({"agent": "claude"}))
        .await;
    let row = listed["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["identity"]["nativeSessionId"] == source)
        .expect("unwritten forks keep the source native id claimed");
    assert!(row.get("hiddenReason").is_none_or(Value::is_null), "{row}");

    // Single delete refuses and names both unwritten forks.
    let identity = json!({"agent": "claude", "transport": "native", "nativeSessionId": source});
    let refused = h
        .try_call(
            "nativeHistory.delete",
            json!({"identity": identity, "nativeClientsClosed": true}),
        )
        .await
        .unwrap_err();
    assert!(refused.contains(&fork_a_id), "{refused}");
    assert!(refused.contains(&fork_b_id), "{refused}");
    assert!(source_path.exists());

    // Batch delete refuses this item with the same reason.
    let batch = h
        .call(
            "nativeHistory.deleteMany",
            json!({"identities": [identity], "nativeClientsClosed": true}),
        )
        .await;
    assert_eq!(batch["results"][0]["status"], "refused", "{batch}");
    let batch_reason = batch["results"][0]["reason"].as_str().unwrap();
    assert!(batch_reason.contains(&fork_a_id), "{batch}");
    assert!(batch_reason.contains(&fork_b_id), "{batch}");
    assert!(source_path.exists());

    // Deleting one fork leaves the other still blocking deletion.
    h.call("session.delete", json!({"sessionId": fork_b_id}))
        .await;
    let refused_again = h
        .try_call(
            "nativeHistory.delete",
            json!({"identity": identity, "nativeClientsClosed": true}),
        )
        .await
        .unwrap_err();
    assert!(refused_again.contains(&fork_a_id), "{refused_again}");
    assert!(!refused_again.contains(&fork_b_id), "{refused_again}");

    // Once the remaining fork sends its first message and writes its own
    // transcript, the source is no longer claimed and can be deleted.
    h.call(
        "session.open",
        json!({"sessionId": fork_a_id, "allowReplacement": false}),
    )
    .await;
    h.turn_in(&json!(fork_a_id), "third").await;
    let after_write = h
        .call("nativeHistory.list", json!({"agent": "claude"}))
        .await;
    assert!(
        !after_write["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["identity"]["nativeSessionId"] == source),
        "source should no longer be claimed after its fork wrote its own transcript: {after_write}"
    );
    let hidden_after_write = h
        .call(
            "nativeHistory.list",
            json!({"agent": "claude", "includeHidden": true}),
        )
        .await;
    let hidden_row = hidden_after_write["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["identity"]["nativeSessionId"] == source)
        .unwrap();
    assert_eq!(hidden_row["hiddenReason"], "other_program");

    let deleted = h
        .call(
            "nativeHistory.delete",
            json!({"identity": identity, "nativeClientsClosed": true}),
        )
        .await;
    assert_eq!(deleted["success"], true, "{deleted}");
    assert!(!source_path.exists());

    // And the written fork still reopens cleanly as itself.
    h.call("session.close", json!({"sessionId": fork_a_id}))
        .await;
    h.call(
        "session.open",
        json!({"sessionId": fork_a_id, "allowReplacement": false}),
    )
    .await;
    h.stop().await;
}
