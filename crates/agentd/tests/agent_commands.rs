//! Commands whose native form is not something the model reads, through
//! production dispatch: `/init` (Codex's TUI sends a fixed AGENTS.md prompt,
//! Muse's is `muse init` with no model call) and Codex's `/hooks`
//! (`hooks/list`). The transcript keeps the command as typed, and an argument
//! the native command does not take is refused before anything is sent. Owned
//! stand-ins; no model.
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
    async fn new(agent: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let (variable, file, transport) = match agent {
            "codex" => ("SYNCHORD_CODEX_PATH", "codex", "native"),
            _ => ("SYNCHORD_MUSE_PATH", "muse", "msp"),
        };
        let stand_in = root.path().join(file);
        std::fs::write(&stand_in, include_str!("fixtures/session-fork.py")).unwrap();
        std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env(variable, &stand_in)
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
        let created = h
            .call(
                "session.create",
                json!({"agent":agent,"workspacePath":h.root.path(),"transport":transport}),
            )
            .await
            .unwrap();
        assert!(
            created["snapshot"]["commands"]
                .as_array()
                .unwrap()
                .iter()
                .any(|command| command["name"] == "init"),
            "/init is offered"
        );
        h.session = created["snapshot"]["sessionId"].clone();
        h
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        timeout(Duration::from_secs(20), self.rpc.call(method, params))
            .await
            .unwrap()
            .map_err(|error| error.to_string())
    }

    /// Send a prompt and wait until the conversation is idle again.
    async fn turn(&self, prompt: &str) -> Value {
        let started = self
            .call(
                "turn.start",
                json!({"sessionId":self.session,"prompt":prompt}),
            )
            .await
            .unwrap();
        timeout(Duration::from_secs(5), async {
            loop {
                let snapshot = self
                    .call("session.snapshot", json!({"sessionId":self.session}))
                    .await
                    .unwrap();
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

    async fn events(&self) -> Vec<Value> {
        self.call(
            "session.events",
            json!({"sessionId":self.session,"afterSeq":0}),
        )
        .await
        .unwrap()["events"]
            .as_array()
            .unwrap()
            .clone()
    }

    fn log(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    async fn stop(mut self) {
        self.call("agentd.shutdown", json!({})).await.unwrap();
        let _ = timeout(Duration::from_secs(5), self.child.wait()).await;
    }
}

#[tokio::test]
async fn codex_init_sends_the_tuis_prompt_and_refuses_an_argument() {
    let h = Harness::new("codex").await;
    let sent_texts = || -> Vec<String> {
        h.log()
            .into_iter()
            .filter(|call| call["request"]["method"] == "turn/start")
            .map(|call| {
                call["request"]["params"]["input"][0]["text"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect()
    };
    let refused = h
        .call(
            "turn.start",
            json!({"sessionId":h.session,"prompt":"/init for the backend only"}),
        )
        .await
        .unwrap_err();
    assert!(refused.contains("takes no argument"), "{refused}");
    assert!(sent_texts().is_empty(), "nothing reached Codex");

    h.turn("/init").await;
    let sent = sent_texts();
    assert_eq!(sent.len(), 1);
    assert!(
        sent[0].starts_with("Generate a file named AGENTS.md"),
        "{}",
        sent[0]
    );
    let prompts: Vec<Value> = h
        .events()
        .await
        .into_iter()
        .filter(|event| event["event"]["type"] == "turn_started")
        .map(|event| event["event"]["prompt"].clone())
        .collect();
    assert_eq!(prompts, [json!("/init")]);
    h.stop().await;
}

#[tokio::test]
async fn muse_init_runs_muse_init_in_the_workspace_without_a_model_turn() {
    let h = Harness::new("muse").await;
    let output = |turn: &Value, events: &[Value]| -> String {
        events
            .iter()
            .filter(|event| event["turnId"] == *turn && event["event"]["type"] == "command_output")
            .map(|event| event["event"]["text"].as_str().unwrap().to_owned())
            .collect()
    };

    let refused = h
        .call(
            "turn.start",
            json!({"sessionId":h.session,"prompt":"/init the backend"}),
        )
        .await
        .unwrap_err();
    assert!(refused.contains("--dry-run or --force"), "{refused}");

    let preview = h.turn("/init --dry-run").await;
    assert!(
        !h.root.path().join("AGENTS.md").exists(),
        "a preview writes nothing"
    );
    let written = h.turn("/init").await;
    assert!(h.root.path().join("AGENTS.md").exists());
    let again = h.turn("/init").await;

    let events = h.events().await;
    assert!(output(&preview, &events).contains("Generated by `muse init`"));
    assert_eq!(output(&written, &events), "Wrote AGENTS.md");
    assert!(output(&again, &events).contains("already exists"));
    for turn in [&preview, &written, &again] {
        let completed = events
            .iter()
            .find(|event| event["turnId"] == *turn && event["event"]["type"] == "turn_completed")
            .unwrap();
        assert_eq!(completed["event"]["status"], "completed");
        assert_eq!(completed["event"]["stop_reason"], "client_command");
    }
    // Run in the conversation's workspace, and never through the model.
    let inits: Vec<Value> = h
        .log()
        .into_iter()
        .filter(|call| call["argv"][0] == "init")
        .collect();
    assert_eq!(inits.len(), 3);
    assert!(
        inits
            .iter()
            .all(|call| std::path::Path::new(call["cwd"].as_str().unwrap())
                == h.root.path().canonicalize().unwrap())
    );
    assert!(
        !h.log()
            .iter()
            .any(|call| call["request"]["method"] == "turn/start"),
        "no model turn was started"
    );
    h.stop().await;
}

#[tokio::test]
async fn codex_hooks_lists_the_workspace_hooks_with_their_trust() {
    let h = Harness::new("codex").await;
    let refused = h
        .call(
            "turn.start",
            json!({"sessionId":h.session,"prompt":"/hooks trust all"}),
        )
        .await
        .unwrap_err();
    assert!(refused.contains("takes no argument"), "{refused}");
    let turn = h.turn("/hooks").await;
    let events = h.events().await;
    let output: String = events
        .iter()
        .filter(|event| event["turnId"] == turn && event["event"]["type"] == "command_output")
        .map(|event| event["event"]["text"].as_str().unwrap().to_owned())
        .collect();
    assert!(
        output.contains("| preToolUse | Bash | echo checked | enabled | untrusted | 30 s |"),
        "{output}"
    );
    let asked: Vec<Value> = h
        .log()
        .into_iter()
        .filter(|call| call["request"]["method"] == "hooks/list")
        .map(|call| call["request"]["params"]["cwds"].clone())
        .collect();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0][0], h.root.path().to_str().unwrap());
    assert!(
        !h.log()
            .iter()
            .any(|call| call["request"]["method"] == "turn/start"),
        "no model turn was started"
    );
    h.stop().await;
}
