//! Production dispatch with an isolated synthetic app-server; no account/model.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbox, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
    _inbox: RpcInbox,
    session: Value,
}

#[tokio::test]
async fn v2_activity_after_a_parent_turn_still_reports_the_child_model() {
    let h = Harness::new("activity").await;
    let row = timeout(Duration::from_secs(15), async {
        loop {
            let list = h.list().await;
            let row = list["subagents"][1].clone();
            if row["model"] == "activity-child-model" && row["reasoningEffort"] == "low" {
                break row;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("late native child activity should be observed");
    assert_eq!(row["id"], "root-0-v2");
    h.stop().await;
}

#[tokio::test]
async fn lists_v1_v2_and_nested_children_with_clean_metadata_and_the_last_message() {
    let h = Harness::new("").await;
    let other = rpc(
        &h.client,
        "session.create",
        json!({
            "workspacePath":h.root.path(), "agent":"codex", "transport":"native"
        }),
    )
    .await["snapshot"]["sessionId"]
        .clone();
    let result = h.list().await;
    let rows = result["subagents"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(result["subagentsOmitted"], false);
    assert_eq!(rows[0]["name"], "Nickname root-0-v1");
    assert!(rows[0].get("agentPath").is_none());
    assert_eq!(rows[1]["agentPath"], "/root/counter");
    assert_eq!(rows[1]["status"], "waiting_for_approval");
    assert_eq!(rows[1]["model"], "child-model-root-0-v2");
    assert_eq!(rows[1]["reasoningEffort"], "high");
    assert_eq!(rows[0]["model"], "child-model-root-0-v1");
    assert!(rows[0].get("reasoningEffort").is_none());
    assert_eq!(rows[2]["status"], "not_loaded");
    assert_eq!(rows[2]["parentId"], "root-0-v2");
    assert_eq!(rows[0]["createdAtUnixMs"], 100000);
    assert_eq!(rows[0]["updatedAtUnixMs"], 200000);
    assert_eq!(rows[0]["lastMessage"]["text"], "root-0-v1 reply 1");
    assert_eq!(rows[0]["lastMessage"]["kind"], "assistant_message");
    assert!(!result.to_string().contains("PRIVATE"));
    assert!(!result.to_string().contains("FIRST-PROMPT"));
    let sibling = rpc(
        &h.client,
        "session.subagents.list",
        json!({"sessionId":other}),
    )
    .await;
    assert!(sibling.to_string().contains("root-1-v1"));
    assert!(!sibling.to_string().contains("root-0"));
    let calls = h.calls();
    assert_eq!(
        calls.iter().filter(|c| c["method"] == "initialize").count(),
        1
    );
    assert!(!calls.iter().any(|c| matches!(
        c["method"].as_str(),
        Some("turn/start" | "thread/resume" | "thread/fork")
    )));
    h.stop().await;
}

#[tokio::test]
async fn replay_is_ordered_bounded_and_does_not_enter_the_parent_history() {
    let h = Harness::new("").await;
    // The conversation's own record, without what its background-task
    // observer reports whenever it first looks: under load that lands after
    // the first read and is not what this test is about.
    let history = |events: Value| -> Vec<Value> {
        events["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|event| event["event"]["type"] != "tasks_changed")
            .cloned()
            .collect()
    };
    let before = history(
        rpc(
            &h.client,
            "session.events",
            json!({"sessionId":h.session,"afterSeq":0}),
        )
        .await,
    );
    let replay = h.read("root-0-grand").await;
    assert_eq!(replay["subagent"]["agentPath"], "/root/counter/nested");
    assert_eq!(replay["subagent"]["model"], "child-model-root-0-grand");
    assert_eq!(replay["subagent"]["reasoningEffort"], "high");
    assert_eq!(replay["itemsOmitted"], false);
    assert_eq!(replay["items"][0]["kind"], "user_message");
    assert_eq!(replay["items"][1]["text"], "root-0-grand reply 1");
    assert_eq!(replay["items"][1]["completedAtUnixMs"], 202000);
    assert_eq!(replay["items"][2]["kind"], "tool");
    assert!(!replay.to_string().contains("PRIVATE"));
    assert_eq!(
        history(
            rpc(
                &h.client,
                "session.events",
                json!({"sessionId":h.session,"afterSeq":0})
            )
            .await
        ),
        before
    );
    assert!(
        h.calls()
            .iter()
            .any(|c| c["method"] == "thread/read" && c["params"]["threadId"] == "root-0-v2")
    );
    h.stop().await;

    let h = Harness::new("bounded").await;
    let list = h.list().await;
    assert_eq!(list["subagents"].as_array().unwrap().len(), 50);
    assert_eq!(list["subagentsOmitted"], true);
    assert_eq!(list["subagents"][0]["lastMessage"]["contentOmitted"], true);
    let replay = h.read("root-0-0").await;
    assert_eq!(replay["itemsOmitted"], true);
    let items = replay["items"].as_array().unwrap();
    assert!(items.len() <= 100);
    assert!(serde_json::to_vec(items).unwrap().len() < 257 * 1024);
    assert_eq!(items.last().unwrap()["id"], "message-0");
    for item in items {
        assert!(item["text"].as_str().unwrap().len() <= 4096);
        assert_eq!(item["contentOmitted"], true);
    }
    h.stop().await;
}

#[tokio::test]
async fn foreign_forks_paths_cycles_and_mismatched_ids_are_refused_before_reading_content() {
    let h = Harness::new("").await;
    for id in [
        "root-0",
        "foreign",
        "side",
        "cycle-a",
        "wrong-id",
        "unknown",
        "/root/counter",
    ] {
        refused(
            &h.client,
            "session.subagents.read",
            json!({"sessionId":h.session,"subagentId":id}),
        )
        .await;
    }
    assert!(!h.calls().iter().any(|c| c["method"] == "thread/items/list"));
    for params in [
        json!({"sessionId":h.session,"subagentId":""}),
        json!({"sessionId":h.session,"subagentId":"root-0-v1","resume":true}),
    ] {
        assert!(
            refused(&h.client, "session.subagents.read", params)
                .await
                .contains("-32602")
        );
    }
    h.stop().await;
    let h = Harness::new("foreign-list").await;
    refused(
        &h.client,
        "session.subagents.list",
        json!({"sessionId":h.session}),
    )
    .await;
    assert!(!h.calls().iter().any(|c| c["method"] == "thread/items/list"));
    h.stop().await;
}

#[tokio::test]
async fn native_errors_and_missing_history_are_not_successful_empty_views() {
    for case in ["failure", "malformed", "duplicate", "oversized"] {
        let h = Harness::new(case).await;
        refused(
            &h.client,
            "session.subagents.list",
            json!({"sessionId":h.session}),
        )
        .await;
        assert!(!h.calls().iter().any(|c| c["method"] == "thread/items/list"));
        h.stop().await;
    }
    let h = Harness::new("preview-failure").await;
    let rows = h.list().await;
    assert!(rows["subagents"][1].get("lastMessage").is_none());
    assert!(
        rows["subagents"][1]["lastMessageUnavailableReason"]
            .as_str()
            .unwrap()
            .contains("unavailable")
    );
    refused(
        &h.client,
        "session.subagents.read",
        json!({"sessionId":h.session,"subagentId":"root-0-v2"}),
    )
    .await;
    h.stop().await;
    let h = Harness::new("malformed-history").await;
    refused(
        &h.client,
        "session.subagents.read",
        json!({"sessionId":h.session,"subagentId":"root-0-v1"}),
    )
    .await;
    h.stop().await;
    let h = Harness::new("empty-history").await;
    let replay = h.read("root-0-v1").await;
    assert_eq!(replay["items"], json!([]));
    assert_eq!(replay["itemsOmitted"], false);
    assert!(
        replay["subagent"]
            .get("lastMessageUnavailableReason")
            .is_none()
    );
    h.stop().await;
}

#[tokio::test]
async fn closed_dormant_codex_and_unrelated_claude_parents_do_not_launch_or_resume_a_host() {
    let h = Harness::new("").await;
    let other = rpc(
        &h.client,
        "session.create",
        json!({
            "workspacePath":h.root.path(),"agent":"claude","transport":"native"
        }),
    )
    .await["snapshot"]["sessionId"]
        .clone();
    rpc(&h.client, "session.close", json!({"sessionId":h.session})).await;
    let before = h.calls();
    let claude_list = rpc(
        &h.client,
        "session.subagents.list",
        json!({"sessionId":other}),
    )
    .await;
    assert_eq!(claude_list["subagents"], json!([]));
    refused(
        &h.client,
        "session.subagents.read",
        json!({"sessionId":other,"subagentId":"root-0-v1"}),
    )
    .await;
    for id in [h.session.clone(), json!("unknown")] {
        refused(&h.client, "session.subagents.list", json!({"sessionId":id})).await;
        refused(
            &h.client,
            "session.subagents.read",
            json!({"sessionId":id,"subagentId":"root-0-v1"}),
        )
        .await;
    }
    rpc(
        &h.client,
        "session.open",
        json!({"sessionId":h.session,"deferStart":true}),
    )
    .await;
    refused(
        &h.client,
        "session.subagents.list",
        json!({"sessionId":h.session}),
    )
    .await;
    refused(
        &h.client,
        "session.subagents.read",
        json!({"sessionId":h.session,"subagentId":"root-0-v1"}),
    )
    .await;
    assert_eq!(h.calls(), before);
    h.stop().await;
}

#[tokio::test]
async fn polling_does_not_keep_the_parent_alive_or_change_its_focus() {
    let h = Harness::with_idle("empty", "300").await;
    timeout(Duration::from_secs(5), async {
        loop {
            match h
                .client
                .call("session.subagents.list", json!({"sessionId":h.session}))
                .await
            {
                Ok(result) => assert_eq!(result, json!({"subagents":[],"subagentsOmitted":false})),
                Err(_) => break,
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("polling must not delay idle release");
    let calls = h.calls();
    assert!(calls.iter().any(|c| c["method"] == "thread/unsubscribe"));
    assert_eq!(
        calls
            .iter()
            .filter(|c| c["method"] == "thread/start")
            .count(),
        1
    );
    assert!(!calls.iter().any(|c| c["method"] == "thread/resume"));
    h.stop().await;
}

#[tokio::test]
async fn all_command_aliases_are_controls_even_while_a_parent_turn_runs() {
    let h = Harness::new("").await;
    for command in ["/agents", "/agent", " / SUBAGENTS"] {
        for method in ["turn.start", "turn.enqueue"] {
            assert!(
                refused(
                    &h.client,
                    method,
                    json!({"sessionId":h.session,"prompt":command})
                )
                .await
                .contains("subagent views")
            );
        }
    }
    let turn = rpc(
        &h.client,
        "turn.start",
        json!({"sessionId":h.session,"prompt":"hold"}),
    )
    .await["turnId"]
        .clone();
    for command in ["/agents", "/agent", "/subagents"] {
        assert!(
            refused(
                &h.client,
                "turn.steer",
                json!({"sessionId":h.session,"turnId":turn,"prompt":command})
            )
            .await
            .contains("subagent views")
        );
    }
    h.list().await;
    h.read("root-0-v1").await;
    let calls = h.calls();
    assert_eq!(
        calls.iter().filter(|c| c["method"] == "turn/start").count(),
        1
    );
    assert!(!calls.iter().any(|c| c["method"] == "turn/interrupt"));
    h.stop().await;
}

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Value {
    timeout(Duration::from_secs(15), client.call(method, params))
        .await
        .unwrap()
        .unwrap()
}

async fn refused(client: &RpcClient, method: &str, params: Value) -> String {
    timeout(Duration::from_secs(15), client.call(method, params))
        .await
        .unwrap()
        .unwrap_err()
        .to_string()
}

impl Harness {
    async fn new(case: &str) -> Self {
        Self::with_idle(case, "86400000").await
    }

    async fn with_idle(case: &str, idle: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        for (name, source) in [
            ("codex", include_str!("fixtures/codex-subagent-views.py")),
            ("claude", include_str!("fixtures/turn-handoff.py")),
        ] {
            let file = root.path().join(name);
            std::fs::write(&file, source).unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_CODEX_PATH", root.path().join("codex"))
            .env("SYNCHORD_CLAUDE_PATH", root.path().join("claude"))
            .env("SUBAGENTS_CASE", case)
            .env("SYNCHORD_IDLE_RELEASE_MS", idle)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        let created = rpc(
            &client,
            "session.create",
            json!({
                "workspacePath":root.path(), "agent":"codex", "transport":"native"
            }),
        )
        .await;
        let command = created["snapshot"]["commands"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "agents")
            .unwrap();
        assert_eq!(command["action"]["type"], "show_subagents");
        Self {
            root,
            child,
            client,
            _inbox: inbox,
            session: created["snapshot"]["sessionId"].clone(),
        }
    }

    async fn list(&self) -> Value {
        rpc(
            &self.client,
            "session.subagents.list",
            json!({"sessionId":self.session}),
        )
        .await
    }

    async fn read(&self, child: &str) -> Value {
        rpc(
            &self.client,
            "session.subagents.read",
            json!({"sessionId":self.session,"subagentId":child}),
        )
        .await
    }

    fn calls(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("calls.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    async fn stop(mut self) {
        rpc(&self.client, "agentd.shutdown", json!({})).await;
        timeout(Duration::from_secs(10), self.child.wait())
            .await
            .unwrap()
            .unwrap();
    }
}
