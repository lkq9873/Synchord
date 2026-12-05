#![cfg(unix)]

use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};

use serde_json::{Value, json};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{process::Command, time::timeout};

struct Agent {
    id: &'static str,
    transport: &'static str,
    standing: &'static str,
    temporary: &'static str,
}

const AGENTS: [Agent; 4] = [
    Agent {
        id: "codex",
        transport: "native",
        standing: "gpt-6-luna",
        temporary: "gpt-6-sol",
    },
    Agent {
        id: "claude",
        transport: "native",
        standing: "haiku",
        temporary: "sonnet",
    },
    Agent {
        id: "grok",
        transport: "acp",
        standing: "grok-4.5",
        temporary: "grok-4.6",
    },
    Agent {
        id: "muse",
        transport: "msp",
        standing: "muse-spark-1.2",
        temporary: "muse-spark-1.3",
    },
];

struct Harness {
    root: tempfile::TempDir,
    child: tokio::process::Child,
    rpc: RpcClient,
    session: Value,
}

impl Harness {
    async fn start(agent: &Agent) -> Self {
        let root = tempfile::tempdir().unwrap();
        let fixture = root.path().join(agent.id);
        std::fs::write(&fixture, include_str!("fixtures/turn-model.py")).unwrap();
        std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o755)).unwrap();
        let workspace = root.path().join("workspace");
        std::fs::create_dir(&workspace).unwrap();
        let titles = root.path().join("state/conversation-titles");
        std::fs::create_dir_all(&titles).unwrap();
        std::fs::write(
            titles.join("settings.json"),
            r#"{"generateSessionTitles":false,"generateMuseTitles":false}"#,
        )
        .unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env(
                format!("SYNCHORD_{}_PATH", agent.id.to_uppercase()),
                fixture,
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (rpc, mut inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        tokio::spawn(async move { while inbox.recv().await.is_some() {} });
        let response = call(
            &rpc,
            "session.create",
            json!({
                "agent":agent.id, "transport":agent.transport, "workspacePath":workspace,
                "model":agent.standing,
            }),
        )
        .await;
        Self {
            root,
            child,
            rpc,
            session: response["snapshot"]["sessionId"].clone(),
        }
    }

    async fn send(&self, prompt: &str, model: Option<&str>) -> Value {
        call(
            &self.rpc,
            "turn.start",
            json!({
                "sessionId":self.session,"prompt":prompt,"modelForTurn":model,
            }),
        )
        .await["turnId"]
            .clone()
    }

    async fn terminal(&self, turn: &Value, agent: &Agent, status: &str, override_used: bool) {
        let snapshot = timeout(Duration::from_secs(10), async {
            loop {
                let snapshot = call(
                    &self.rpc,
                    "session.snapshot",
                    json!({"sessionId":self.session}),
                )
                .await;
                if snapshot["turns"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|item| item["turnId"] == *turn && item["status"] != "running")
                {
                    break snapshot;
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("turn should finish");
        let item = snapshot["turns"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["turnId"] == *turn)
            .unwrap();
        assert_eq!(item["status"], status, "{} {item}", agent.id);
        if override_used {
            assert_eq!(item["modelForTurn"], agent.temporary, "{} {item}", agent.id);
        } else {
            assert!(item.get("modelForTurn").is_none(), "{item}");
        }
        let model = snapshot["configOptions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|option| option["id"] == "model")
            .unwrap();
        assert_eq!(
            model["currentValue"], agent.standing,
            "{} {model}",
            agent.id
        );
    }

    fn trace(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("native-models"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    async fn stop(mut self) {
        call(&self.rpc, "agentd.shutdown", json!({})).await;
        assert!(
            timeout(Duration::from_secs(10), self.child.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
    }
}

async fn call(rpc: &RpcClient, method: &str, params: Value) -> Value {
    timeout(Duration::from_secs(15), rpc.call(method, params))
        .await
        .unwrap()
        .unwrap_or_else(|error| panic!("{method}: {error}"))
}

#[tokio::test]
async fn model_is_restored_before_the_next_prompt_after_success_failure_and_cancel() {
    for agent in &AGENTS {
        let h = Harness::start(agent).await;
        for (prompt, status) in [
            ("success", "completed"),
            ("fail", "failed"),
            ("hold", "cancelled"),
        ] {
            let first = h.trace().len();
            let turn = h.send(prompt, Some(agent.temporary)).await;
            if prompt == "hold" {
                timeout(Duration::from_secs(4), async {
                    while !h.trace().iter().any(|row| row["prompt"] == "hold") {
                        tokio::time::sleep(Duration::from_millis(15)).await;
                    }
                })
                .await
                .unwrap();
                assert_eq!(
                    call(
                        &h.rpc,
                        "turn.cancel",
                        json!({"sessionId":h.session, "turnId":turn})
                    )
                    .await["cancelled"],
                    true
                );
            }
            h.terminal(&turn, agent, status, true).await;
            let trace = h.trace();
            assert!(
                trace[first..].ends_with(&[
                    json!({"prompt":prompt,"model":agent.temporary}),
                    json!({"select":agent.standing}),
                ]),
                "{} {trace:?}",
                agent.id
            );
            let next = h.send("next", None).await;
            h.terminal(&next, agent, "completed", false).await;
            assert_eq!(
                h.trace().last().unwrap(),
                &json!({"prompt":"next","model":agent.standing})
            );
        }
        h.stop().await;
    }
}

#[tokio::test]
async fn refused_restoration_is_journaled_and_prevents_a_send_on_the_wrong_model() {
    for agent in &AGENTS {
        let h = Harness::start(agent).await;
        std::fs::write(h.root.path().join("refuse-restoration"), "").unwrap();
        let turn = h.send("success", Some(agent.temporary)).await;
        h.terminal(&turn, agent, "completed", true).await;
        let events = call(
            &h.rpc,
            "session.events",
            json!({"sessionId":h.session,"afterSeq":0}),
        )
        .await;
        let notices = events["events"].as_array().unwrap();
        assert!(
            notices.iter().any(|event| {
                event["turnId"] == turn
                    && event["event"]["type"] == "notice"
                    && event["event"]["text"]
                        .as_str()
                        .unwrap()
                        .contains("test refusal")
            }),
            "{} {notices:?}",
            agent.id
        );
        let error = timeout(
            Duration::from_secs(10),
            h.rpc.call(
                "turn.start",
                json!({
                    "sessionId":h.session,"prompt":"must stay unsent",
                }),
            ),
        )
        .await
        .unwrap()
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Reopen this conversation before continuing.")
        );
        assert!(
            !h.trace()
                .iter()
                .any(|row| row["prompt"] == "must stay unsent")
        );
        h.stop().await;
    }
}

#[tokio::test]
async fn host_exit_is_visible_and_reopen_selects_the_standing_model() {
    for agent in &AGENTS {
        let h = Harness::start(agent).await;
        let turn = h.send("exit", Some(agent.temporary)).await;
        h.terminal(&turn, agent, "failed", true).await;
        timeout(Duration::from_secs(10), async {
            loop {
                let snapshot =
                    call(&h.rpc, "session.snapshot", json!({"sessionId":h.session})).await;
                if snapshot["runtime"] == "exited" {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .unwrap();
        call(&h.rpc, "session.close", json!({"sessionId":h.session})).await;
        call(&h.rpc, "session.open", json!({"sessionId":h.session})).await;
        if agent.id != "claude" {
            assert_eq!(
                std::fs::read_to_string(h.root.path().join("sticky-model")).unwrap(),
                agent.standing,
                "{} should restore the native model on reopen, before sending",
                agent.id
            );
        }
        let next = h.send("next", None).await;
        h.terminal(&next, agent, "completed", false).await;
        assert_eq!(
            h.trace().last().unwrap(),
            &json!({"prompt":"next","model":agent.standing})
        );
        h.stop().await;
    }
}
