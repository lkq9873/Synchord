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
        let root = tempfile::tempdir().unwrap();
        for (name, source) in [
            ("codex", include_str!("fixtures/codex-memories.py")),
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
            .env("MEMORIES_CASE", case)
            .env("SYNCHORD_IDLE_RELEASE_MS", "86400000")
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
            .find(|c| c["name"] == "memories")
            .unwrap();
        assert_eq!(command["action"]["type"], "manage_memories");
        Self {
            root,
            child,
            client,
            _inbox: inbox,
            session: created["snapshot"]["sessionId"].clone(),
        }
    }

    async fn read(&self) -> Value {
        rpc(
            &self.client,
            "session.memories.read",
            json!({"sessionId":self.session}),
        )
        .await
    }

    async fn update(&self, mut changes: Value) -> Value {
        changes["sessionId"] = self.session.clone();
        rpc(&self.client, "session.memories.update", changes).await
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

#[tokio::test]
async fn controls_save_global_defaults_but_generation_targets_only_the_selected_thread() {
    let h = Harness::new("").await;
    let sibling = rpc(
        &h.client,
        "session.create",
        json!({
            "workspacePath":h.root.path(), "agent":"codex", "transport":"native"
        }),
    )
    .await["snapshot"]["sessionId"]
        .clone();
    assert_eq!(
        h.read().await,
        json!({"settings":{
            "enabled":false, "useMemories":true, "generateMemories":true
        }})
    );
    let enabled = rpc(
        &h.client,
        "session.memories.enable",
        json!({"sessionId":h.session}),
    )
    .await;
    assert_eq!(
        enabled,
        json!({"configSaved":true, "settings":{
        "enabled":true, "useMemories":true, "generateMemories":true
    }, "warnings":[]})
    );
    assert!(
        !h.calls()
            .iter()
            .any(|c| c["method"] == "thread/memoryMode/set")
    );
    let result = h.update(json!({"useMemories":false})).await;
    assert_eq!(result["settings"]["useMemories"], false);
    assert!(result.get("currentThreadGenerationApplied").is_none());
    assert!(
        !h.calls()
            .iter()
            .any(|c| c["method"] == "thread/memoryMode/set")
    );
    let result = h.update(json!({"generateMemories":false})).await;
    assert_eq!(result["configSaved"], true);
    assert_eq!(result["currentThreadGenerationApplied"], true);
    assert_eq!(result["warnings"], json!([]));
    let sibling_settings = rpc(
        &h.client,
        "session.memories.read",
        json!({"sessionId":sibling}),
    )
    .await;
    assert_eq!(sibling_settings["settings"], result["settings"]);
    assert_eq!(
        h.update(json!({"generateMemories":true})).await["currentThreadGenerationApplied"],
        true
    );
    let calls = h.calls();
    let modes: Vec<_> = calls
        .iter()
        .filter(|c| c["method"] == "thread/memoryMode/set")
        .map(|c| c["params"].clone())
        .collect();
    assert_eq!(
        modes,
        vec![
            json!({"threadId":"thread-0", "mode":"disabled"}),
            json!({"threadId":"thread-0", "mode":"enabled"})
        ]
    );
    for (i, call) in calls.iter().enumerate() {
        if call["method"] == "thread/memoryMode/set" {
            assert_eq!(calls[i - 1]["method"], "config/batchWrite");
        }
        if call["method"] == "config/read" {
            assert_eq!(call["params"]["cwd"], h.root.path().to_str().unwrap());
        }
    }
    assert_eq!(
        calls.iter().filter(|c| c["method"] == "initialize").count(),
        1
    );
    assert!(!calls.iter().any(|c| c["method"] == "turn/start"));
    let events = rpc(
        &h.client,
        "session.events",
        json!({"sessionId":h.session,"afterSeq":0}),
    )
    .await;
    assert!(!events.to_string().contains("PRIVATE-CONFIG"));
    let snapshot = rpc(
        &h.client,
        "session.snapshot",
        json!({"sessionId":h.session}),
    )
    .await;
    assert_eq!(snapshot["turns"], json!([]));
    h.stop().await;
}

#[tokio::test]
async fn partial_success_can_retry_the_thread_update_without_losing_the_saved_defaults() {
    let h = Harness::new("mode-failure").await;
    let result = h.update(json!({"generateMemories":false})).await;
    assert_eq!(result["configSaved"], true);
    assert_eq!(result["settings"]["generateMemories"], false);
    assert_eq!(result["currentThreadGenerationApplied"], false);
    assert!(
        result["warnings"][0]
            .as_str()
            .unwrap()
            .contains("thread memory mode unavailable")
    );
    // Same value as the now-saved global default must still retry this thread.
    let result = h.update(json!({"generateMemories":false})).await;
    assert_eq!(result["currentThreadGenerationApplied"], true);
    assert_eq!(result["warnings"], json!([]));
    h.stop().await;
}

#[tokio::test]
async fn failed_readback_and_overrides_never_report_requested_values_as_effective_settings() {
    let h = Harness::new("readback-failure").await;
    let result = h.update(json!({"generateMemories":false})).await;
    assert_eq!(result["configSaved"], true);
    assert_eq!(result["currentThreadGenerationApplied"], true);
    assert!(result.get("settings").is_none());
    assert!(!result["warnings"].as_array().unwrap().is_empty());
    h.stop().await;

    let h = Harness::new("override").await;
    let result = h
        .update(json!({"useMemories":false,"generateMemories":false}))
        .await;
    assert_eq!(result["configSaved"], true);
    assert_eq!(result["currentThreadGenerationApplied"], true);
    assert_eq!(result["settings"]["useMemories"], true);
    assert_eq!(result["settings"]["generateMemories"], true);
    assert!(!result["warnings"].as_array().unwrap().is_empty());
    let enabled = rpc(
        &h.client,
        "session.memories.enable",
        json!({"sessionId":h.session}),
    )
    .await;
    assert_eq!(enabled["settings"]["enabled"], false);
    assert!(!enabled["warnings"].as_array().unwrap().is_empty());
    h.stop().await;
}

#[tokio::test]
async fn unsupported_and_failed_native_controls_are_errors_without_fallbacks() {
    for case in ["unsupported", "malformed", "write-failure", "reset-failure"] {
        let h = Harness::new(case).await;
        let (method, params) = match case {
            "write-failure" => (
                "session.memories.update",
                json!({"sessionId":h.session,"generateMemories":false}),
            ),
            "reset-failure" => (
                "session.memories.reset",
                json!({"sessionId":h.session,"confirm":true}),
            ),
            _ => ("session.memories.read", json!({"sessionId":h.session})),
        };
        assert!(refused(&h.client, method, params).await.contains("Codex"));
        assert!(!h.calls().iter().any(|c| matches!(
            c["method"].as_str(),
            Some("turn/start" | "thread/resume" | "thread/memoryMode/set")
        )));
        h.stop().await;
    }
}

#[tokio::test]
async fn reset_requires_explicit_confirmation_and_preserves_settings_and_history() {
    let h = Harness::new("").await;
    h.update(json!({"useMemories":false})).await;
    let before = h.read().await;
    let events = rpc(
        &h.client,
        "session.events",
        json!({"sessionId":h.session,"afterSeq":0}),
    )
    .await;
    for params in [
        json!({"sessionId":h.session}),
        json!({"sessionId":h.session,"confirm":false}),
    ] {
        assert!(
            refused(&h.client, "session.memories.reset", params)
                .await
                .contains("-32602")
        );
    }
    assert!(!h.calls().iter().any(|c| c["method"] == "memory/reset"));
    assert_eq!(
        rpc(
            &h.client,
            "session.memories.reset",
            json!({"sessionId":h.session,"confirm":true})
        )
        .await,
        json!({"reset":true})
    );
    assert_eq!(h.read().await, before);
    assert_eq!(
        rpc(
            &h.client,
            "session.events",
            json!({"sessionId":h.session,"afterSeq":0})
        )
        .await,
        events
    );
    assert!(!h.calls().iter().any(|c| c["method"] == "turn/start"));
    h.stop().await;
}

#[tokio::test]
async fn invalid_inputs_and_ineligible_sessions_never_start_resume_or_mutate_codex() {
    let h = Harness::new("").await;
    for params in [
        json!({"sessionId":h.session}),
        json!({"sessionId":h.session,"useMemories":"false"}),
        json!({"sessionId":h.session,"generateMemories":false,"threadId":"thread-1"}),
        json!({"sessionId":h.session,"useMemories":false,"filePath":"arbitrary"}),
    ] {
        assert!(
            refused(&h.client, "session.memories.update", params)
                .await
                .contains("-32602")
        );
    }
    let other = rpc(
        &h.client,
        "session.create",
        json!({
            "workspacePath":h.root.path(), "agent":"claude", "transport":"native"
        }),
    )
    .await["snapshot"]["sessionId"]
        .clone();
    rpc(&h.client, "session.close", json!({"sessionId":h.session})).await;
    let before = h.calls();
    for session in [other, h.session.clone(), json!("unknown")] {
        for method in [
            "session.memories.read",
            "session.memories.enable",
            "session.memories.update",
            "session.memories.reset",
        ] {
            let mut params = json!({"sessionId":session});
            if method.ends_with("update") {
                params["generateMemories"] = json!(false);
            }
            if method.ends_with("reset") {
                params["confirm"] = json!(true);
            }
            refused(&h.client, method, params).await;
        }
    }
    rpc(
        &h.client,
        "session.open",
        json!({"sessionId":h.session,"deferStart":true}),
    )
    .await;
    refused(
        &h.client,
        "session.memories.read",
        json!({"sessionId":h.session}),
    )
    .await;
    assert_eq!(
        h.calls(),
        before,
        "controls must not wake a closed or dormant session"
    );
    h.stop().await;
}

#[tokio::test]
async fn slash_command_never_enters_a_prompt_or_queue_even_during_a_turn() {
    let h = Harness::new("").await;
    for prompt in ["/memories", " / MEMORIES reset"] {
        for method in ["turn.start", "turn.enqueue"] {
            assert!(
                refused(
                    &h.client,
                    method,
                    json!({"sessionId":h.session,"prompt":prompt})
                )
                .await
                .contains("memory controls")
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
    assert!(
        refused(
            &h.client,
            "turn.steer",
            json!({"sessionId":h.session,"turnId":turn,"prompt":"/memories"})
        )
        .await
        .contains("memory controls")
    );
    // Controls operate alongside an active turn without interrupting it.
    h.update(json!({"generateMemories":false})).await;
    let calls = h.calls();
    assert_eq!(
        calls.iter().filter(|c| c["method"] == "turn/start").count(),
        1
    );
    assert!(!calls.iter().any(|c| c["method"] == "turn/interrupt"));
    h.stop().await;
}

#[tokio::test]
async fn selected_memory_distinguishes_summary_empty_unsupported_and_failure_without_recording() {
    for (case, status) in [
        ("summary", "available"),
        ("", "empty"),
        ("summary-unsupported", "unsupported"),
    ] {
        let h = Harness::new(case).await;
        let read = || {
            rpc(
                &h.client,
                "session.memory.read",
                json!({"sessionId":h.session}),
            )
        };
        let response = read().await;
        assert_eq!(response["memory"]["status"], status);
        if status == "available" {
            assert_eq!(response["memory"]["summary"], "SYNTHETIC SELECTED MEMORY");
        } else {
            assert!(response["memory"]["reason"].is_string());
        }
        // Reopen the exact saved identity and read it without a model turn.
        rpc(&h.client, "session.close", json!({"sessionId":h.session})).await;
        refused(
            &h.client,
            "session.memory.read",
            json!({"sessionId":h.session}),
        )
        .await;
        rpc(&h.client, "session.open", json!({"sessionId":h.session})).await;
        assert_eq!(read().await, response);
        let events = rpc(
            &h.client,
            "session.events",
            json!({"sessionId":h.session,"afterSeq":0}),
        )
        .await;
        assert!(!events.to_string().contains("SYNTHETIC SELECTED MEMORY"));
        let calls = h.calls();
        assert!(!calls.iter().any(|c| c["method"] == "turn/start"));
        assert!(
            calls
                .iter()
                .filter(|c| c["method"] == "thread/memory/read")
                .all(|c| c["params"] == json!({"threadId":"thread-0"}))
        );
        h.stop().await;
    }
    for case in ["summary-malformed", "summary-missing", "summary-failure"] {
        let h = Harness::new(case).await;
        assert!(
            refused(
                &h.client,
                "session.memory.read",
                json!({"sessionId":h.session})
            )
            .await
            .contains("Codex")
        );
        h.stop().await;
    }
}

#[tokio::test]
async fn selected_memory_is_read_only_and_unsupported_agents_say_so() {
    let h = Harness::new("summary").await;
    let other = rpc(
        &h.client,
        "session.create",
        json!({
            "workspacePath":h.root.path(),"agent":"claude","transport":"native"
        }),
    )
    .await["snapshot"]["sessionId"]
        .clone();
    // Claude Code answers the same read from its own reports (an Agent that provides none — Muse Code —
    // is covered as `unsupported` in `muse_side`).
    assert_eq!(
        rpc(&h.client, "session.memory.read", json!({"sessionId":other})).await["memory"]["status"],
        "available"
    );
    refused(
        &h.client,
        "session.memory.read",
        json!({"sessionId":"missing"}),
    )
    .await;
    refused(
        &h.client,
        "session.memory.read",
        json!({"sessionId":h.session,"threadId":"other"}),
    )
    .await;
    let turn = rpc(
        &h.client,
        "turn.start",
        json!({"sessionId":h.session,"prompt":"hold"}),
    )
    .await;
    assert_eq!(
        rpc(
            &h.client,
            "session.memory.read",
            json!({"sessionId":h.session})
        )
        .await["memory"]["status"],
        "available"
    );
    let calls = h.calls();
    assert!(!calls.iter().any(|c| c["method"] == "turn/interrupt"));
    assert_eq!(
        calls.iter().filter(|c| c["method"] == "turn/start").count(),
        1
    );
    rpc(
        &h.client,
        "turn.cancel",
        json!({"sessionId":h.session,"turnId":turn["turnId"]}),
    )
    .await;
    h.stop().await;
}
