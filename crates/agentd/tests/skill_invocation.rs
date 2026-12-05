//! Drive production dispatch, adapters, queue and journal against owned peers.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, SessionId, connect_rpc};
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
    async fn new(agent: &str, hold: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
        command
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("HOLD_TURN", if hold { "1" } else { "0" });
        for (kind, filename) in [
            ("CODEX", "codex"),
            ("CLAUDE", "claude"),
            ("GROK", "grok"),
            ("MUSE", "muse"),
        ] {
            let path = root.path().join(filename);
            std::fs::write(&path, include_str!("fixtures/skill-invocation.py")).unwrap();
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
        let created = h.call("session.create", json!({"agent":agent,"workspacePath":h.root.path(),"transport":if agent=="grok" {"acp"} else if agent=="muse" {"msp"} else {"native"}})).await;
        h.session = created["snapshot"]["sessionId"].clone();
        h
    }
    async fn call(&self, method: &str, params: Value) -> Value {
        timeout(Duration::from_secs(20), self.rpc.call(method, params))
            .await
            .unwrap()
            .unwrap()
    }
    async fn skill(&self) -> Value {
        let catalog = self
            .call("session.skills", json!({"sessionId":self.session}))
            .await;
        assert_eq!(catalog["sessionId"], self.session);
        catalog["entries"][0]["invocation"].clone()
    }
    async fn events(&self) -> Vec<Value> {
        self.call(
            "session.events",
            json!({"sessionId":self.session,"afterSeq":0}),
        )
        .await["events"]
            .as_array()
            .unwrap()
            .clone()
    }
    async fn idle(&self) {
        timeout(Duration::from_secs(5), async {
            loop {
                let snapshot = self
                    .call("session.snapshot", json!({"sessionId":self.session}))
                    .await;
                if snapshot["runtime"] == "ready" {
                    break;
                }
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }
    fn calls(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("calls.jsonl"))
            .unwrap()
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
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

#[tokio::test]
async fn process_agents_receive_native_invocations_and_journal_the_selection() {
    // Antigravity's native scope items are exercised by the persistent
    // Connect peer in antigravity_server_sessions.
    for agent in ["codex", "claude", "grok", "muse"] {
        let h = Harness::new(agent, false).await;
        let skill = h.skill().await;
        let mut foreign = skill["reference"].clone();
        foreign["sessionId"] = json!(SessionId::new());
        assert!(
            h.rpc
                .call(
                    "turn.start",
                    json!({"sessionId":h.session,"prompt":"ignored","skill":foreign})
                )
                .await
                .is_err()
        );
        let arguments = "/context literal $argument";
        h.call(
            "turn.start",
            json!({"sessionId":h.session,"prompt":arguments,"skill":skill["reference"]}),
        )
        .await;
        h.idle().await;
        let events = h.events().await;
        let started = events
            .iter()
            .find(|e| e["event"]["type"] == "turn_started")
            .unwrap();
        assert_eq!(started["event"]["skill"], skill, "{agent}");
        assert_eq!(started["event"]["prompt"], arguments);
        let calls = h.calls();
        let sent = calls
            .iter()
            .find(|c| {
                let r = &c["request"];
                r["method"] == "turn/start"
                    || r["method"] == "session/prompt"
                    || r["type"] == "user"
                    || r["event"] == "user"
            })
            .unwrap();
        let r = &sent["request"];
        match agent {
            "codex" => {
                assert_eq!(
                    r["params"]["input"][0]["text"],
                    format!("$example-skill {arguments}")
                );
                assert_eq!(
                    r["params"]["input"][1],
                    json!({"type":"skill","name":"example-skill","path":h.root.path().join("SKILL.md")})
                );
            }
            "muse" => assert_eq!(
                r["params"]["input"],
                json!([{"type":"skill","selector":"plugin:example-skill","arguments":arguments}])
            ),
            "grok" => assert_eq!(
                r["params"]["prompt"][0]["text"],
                format!("/example-skill {arguments}")
            ),
            _ => assert_eq!(
                r["message"]["content"],
                format!("/example-skill {arguments}")
            ),
        }
        h.call("session.close", json!({"sessionId":h.session}))
            .await;
        assert_eq!(
            h.events()
                .await
                .iter()
                .find(|e| e["event"]["type"] == "turn_started")
                .unwrap()["event"]["skill"],
            skill
        );
        h.stop().await;
    }
}

#[tokio::test]
async fn structured_steering_and_failed_queue_drain_keep_the_original_skill() {
    for agent in ["codex", "muse"] {
        let h = Harness::new(agent, true).await;
        let skill = h.skill().await;
        let started = h
            .call(
                "turn.start",
                json!({"sessionId":h.session,"prompt":"begin"}),
            )
            .await;
        h.call("turn.steer",json!({"sessionId":h.session,"turnId":started["turnId"],"prompt":"now","skill":skill["reference"]})).await;
        let events = h.events().await;
        assert_eq!(
            events
                .iter()
                .find(|e| e["event"]["type"] == "turn_steered")
                .unwrap()["event"]["skill"],
            skill
        );
        let calls = h.calls();
        let steer = &calls
            .iter()
            .find(|c| c["request"]["method"] == "turn/steer")
            .unwrap()["request"]["params"]["input"];
        assert!(
            steer
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["type"] == "skill")
        );
        let queue = h
            .call(
                "turn.enqueue",
                json!({"sessionId":h.session,"prompt":"","skill":skill["reference"]}),
            )
            .await;
        assert_eq!(queue["queued"][0]["skill"], skill);
        h.call(
            "turn.editQueued",
            json!({"sessionId":h.session,"queuedId":queue["queued"][0]["id"],"prompt":"edited"}),
        )
        .await;
        h.call(
            "turn.cancel",
            json!({"sessionId":h.session,"turnId":started["turnId"]}),
        )
        .await;
        h.idle().await;
        std::fs::write(h.root.path().join("removed"), "").unwrap();
        assert!(
            h.rpc
                .call("turn.startNextQueued", json!({"sessionId":h.session}))
                .await
                .is_err()
        );
        let state = h.call("state.snapshot", json!({})).await;
        assert_eq!(state["sessions"][0]["queuedPrompts"][0]["skill"], skill);
        assert_eq!(state["sessions"][0]["queuedPrompts"][0]["prompt"], "edited");
        h.stop().await;
    }
}
