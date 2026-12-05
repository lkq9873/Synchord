//! Production RPC lifecycle against an isolated, persistent local Connect peer.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{path::PathBuf, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbound, RpcRequest, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    rpc: RpcClient,
    requests: tokio::sync::Mutex<tokio::sync::mpsc::Receiver<RpcRequest>>,
}
impl Harness {
    async fn new() -> Self {
        Self::with_server(true).await
    }
    async fn with_server(installed: bool) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let fixture = if installed {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/antigravity-server.py")
        } else {
            root.path().join("missing-language-server")
        };
        // The CLI, retired from Synchord in 1.10.0, installed as a person has
        // it: on the path, and named by the override old setups exported.
        // Starting it is a failure.
        let bin = root.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let retired_cli = bin.join("agy");
        std::fs::write(
            &retired_cli,
            "#!/bin/sh\ntouch \"$HOME/cli-was-launched\"\nexit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(&retired_cli, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env(
                "PATH",
                std::env::join_paths([bin.as_path(), "/usr/bin".as_ref(), "/bin".as_ref()])
                    .unwrap(),
            )
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_ANTIGRAVITY_SERVER_PATH", fixture)
            .env("SYNCHORD_ANTIGRAVITY_PATH", retired_cli)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (rpc, mut inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        let (requests_tx, requests_rx) = tokio::sync::mpsc::channel(32);
        tokio::spawn(async move {
            while let Some(frame) = inbox.recv().await {
                if let RpcInbound::Request(request) = frame {
                    requests_tx.send(request).await.unwrap();
                }
            }
        });
        Self {
            root,
            child,
            rpc,
            requests: tokio::sync::Mutex::new(requests_rx),
        }
    }
    async fn call(&self, method: &str, body: Value) -> Value {
        timeout(Duration::from_secs(15), self.rpc.call(method, body))
            .await
            .unwrap()
            .unwrap()
    }
    async fn create(&self) -> Value {
        self.create_mode(None).await
    }
    async fn create_mode(&self, mode: Option<&str>) -> Value {
        let workspace = self.root.path().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&workspace).unwrap();
        self.call("session.create",json!({"agent":"antigravity","transport":"antigravity_server","workspacePath":workspace,"model":"Gemini 3.6 Flash (Low)","permissionMode":mode})).await
    }
    async fn start(&self, id: &Value, prompt: &str) -> Value {
        self.call("turn.start", json!({"sessionId":id,"prompt":prompt}))
            .await["turnId"]
            .clone()
    }
    async fn events(&self, id: &Value) -> Vec<Value> {
        self.call("session.events", json!({"sessionId":id,"afterSeq":0}))
            .await["events"]
            .as_array()
            .unwrap()
            .clone()
    }
    async fn until(&self, id: &Value, predicate: impl Fn(&[Value]) -> bool) -> Vec<Value> {
        timeout(Duration::from_secs(15), async {
            loop {
                let events = self.events(id).await;
                if predicate(&events) {
                    return events;
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .expect("expected event")
    }
    fn requests(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("fixture-requests"))
            .unwrap_or_default()
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect()
    }
    async fn request(&self) -> RpcRequest {
        timeout(Duration::from_secs(15), self.requests.lock().await.recv())
            .await
            .unwrap()
            .unwrap()
    }
    async fn stop(mut self) {
        self.call("agentd.shutdown", json!({})).await;
        assert!(
            timeout(Duration::from_secs(10), self.child.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
        if let Ok(config) =
            std::fs::read_to_string(self.root.path().join(".gemini/config/config.json"))
        {
            assert_eq!(config, "{\"sentinel\":\"original\"}");
        }
        assert!(!self.requests().iter().any(|r| matches!(
            r["method"].as_str(),
            Some("JetboxWriteState" | "AuthLogout")
        )));
        assert!(!self.root.path().join("cli-was-launched").exists());
    }
}
fn completed(events: &[Value], turn: &Value) -> bool {
    events
        .iter()
        .any(|e| e["turnId"] == *turn && e["event"]["type"] == "turn_completed")
}

#[tokio::test]
async fn account_summary_has_declared_groups_and_a_conversation_is_metered_by_its_models_group() {
    let h = Harness::new().await;
    std::fs::write(h.root.path().join("fixture-auth"), "").unwrap();
    let summary = h.root.path().join("fixture-quota-summary");
    std::fs::write(&summary, "recorded").unwrap();
    let read = h
        .call("agent.health", json!({"agents":["antigravity"]}))
        .await;
    let account = &read["agents"][0];
    assert_eq!(account["auth"], "signed_in");
    // The four declared windows, then the one model no group names, said as
    // not reported.
    assert_eq!(account["quotas"].as_array().unwrap().len(), 5);
    assert_eq!(account["quotas"][4]["label"], "Unavailable measurement");
    assert!(account["quotas"][4]["remainingPercent"].is_null());
    assert_eq!(account["quotas"][0]["label"], "Seven day · Gemini Models");
    assert_eq!(account["quotas"][0]["remainingPercent"], 91);
    assert_eq!(account["quotas"][1]["label"], "Five hour · Gemini Models");
    assert_eq!(account["quotas"][1]["remainingPercent"], 95);
    assert_eq!(account["quotas"][2]["remainingPercent"], 100);
    assert_eq!(account["quotas"][3]["remainingPercent"], 100);
    let flash_models = account["quotas"][0]["models"].as_array().unwrap();
    assert!(flash_models.contains(&json!("Gemini 3.6 Flash (Low)")));
    assert!(flash_models.contains(&json!("Gemini 3.6 Flash (High)")));
    assert_eq!(
        account["quotas"][0]["models"],
        account["quotas"][1]["models"]
    );
    assert!(account["quotasObservedAtMs"].is_number());

    let created = h.create().await;
    let id = &created["snapshot"]["sessionId"];
    assert!(created["snapshot"]["turns"].as_array().unwrap().is_empty());
    // A model a group of the summary names is metered by that group's
    // declared windows, its own reading or none.
    for unread in [false, true] {
        if unread {
            std::fs::write(
                h.root.path().join("fixture-model-unread"),
                "Gemini 3.6 Flash (Low)",
            )
            .unwrap();
        }
        let grouped = h
            .call("session.quota", json!({"sessionId":id,"refresh":true}))
            .await;
        let windows = grouped["quota"]["windows"].as_array().unwrap();
        assert_eq!(windows.len(), 2, "{grouped}");
        assert_eq!(windows[0]["label"], "Seven day · Gemini Models");
        assert_eq!(windows[0]["remainingPercent"], 91);
        assert_eq!(windows[1]["label"], "Five hour · Gemini Models");
        assert_eq!(windows[1]["remainingPercent"], 95);
        assert_eq!(windows[0]["models"], account["quotas"][0]["models"]);
    }
    std::fs::remove_file(h.root.path().join("fixture-model-unread")).unwrap();

    // A model no group names -- Gemini 4 Argon, a week of its own -- keeps its own reading: beside the groups on the account,
    // and as the meter of a conversation on it.
    std::fs::write(h.root.path().join("fixture-model-apart"), "").unwrap();
    let apart = h
        .call("agent.health", json!({"agents":["antigravity"]}))
        .await;
    let rows = apart["agents"][0]["quotas"].as_array().unwrap();
    assert_eq!(rows.len(), 6, "{apart}");
    // After the declared windows, in the server's order of its models.
    let argon_row = rows[4..]
        .iter()
        .find(|row| row["label"] == "Gemini 4 Argon")
        .unwrap();
    assert_eq!(argon_row["remainingPercent"], 13);
    assert_eq!(argon_row["resetsAt"], "2026-10-23T07:00:00Z");
    assert_eq!(argon_row["models"], json!(["Gemini 4 Argon (High)"]));
    let workspace = h.root.path().join("argon");
    std::fs::create_dir(&workspace).unwrap();
    let argon = h
        .call(
            "session.create",
            json!({"agent":"antigravity","transport":"antigravity_server","workspacePath":workspace,"model":"Gemini 4 Argon (High)"}),
        )
        .await;
    let meter = h
        .call(
            "session.quota",
            json!({"sessionId":argon["snapshot"]["sessionId"],"refresh":true}),
        )
        .await;
    let windows = meter["quota"]["windows"].as_array().unwrap();
    assert_eq!(windows.len(), 1, "{meter}");
    assert_eq!(windows[0]["label"], "Gemini 4 Argon (High)");
    assert_eq!(windows[0]["remainingPercent"], 13);
    assert_eq!(windows[0]["models"], json!(["Gemini 4 Argon (High)"]));
    std::fs::remove_file(h.root.path().join("fixture-model-apart")).unwrap();

    // A served empty summary is an absent reading, not permission to invent
    // account windows from model resets. An unavailable route keeps legacy use.
    std::fs::write(&summary, "empty").unwrap();
    let empty = h
        .call("agent.health", json!({"agents":["antigravity"]}))
        .await;
    assert_eq!(empty["agents"][0]["quotas"], json!([]));
    std::fs::remove_file(summary).unwrap();
    let legacy = h
        .call("agent.health", json!({"agents":["antigravity"]}))
        .await;
    assert!(
        legacy["agents"][0]["quotas"]
            .as_array()
            .unwrap()
            .iter()
            .any(|q| {
                q["label"].as_str().unwrap().contains("Gemini 3.6 Flash")
                    && q["remainingPercent"] == 80
            })
    );
    assert!(
        h.events(id)
            .await
            .iter()
            .all(|e| e["event"]["type"] != "turn_started")
    );
    h.stop().await;
}

#[tokio::test]
async fn an_explicit_unknown_server_is_not_labelled_as_the_managed_pin() {
    let h = Harness::new().await;
    let agents = h.call("agent.list", json!({})).await;
    let agent = agents["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|agent| agent["id"] == "antigravity")
        .unwrap();
    assert_eq!(agent["available"], true);
    assert!(agent.get("version").is_none());
    let transport = &agent["transports"][0];
    assert!(transport.get("version").is_none());
    assert_eq!(
        transport["path"],
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/antigravity-server.py")
            .to_string_lossy()
            .as_ref()
    );
    h.stop().await;
}

#[tokio::test]
async fn effort_selects_an_offered_variant_and_reopens_with_the_same_saved_label() {
    let h = Harness::new().await;
    let created = h.call("session.create", json!({
        "agent":"antigravity", "transport":"antigravity_server", "workspacePath":h.root.path(),
        "model":"Gemini 3.6 Flash (Low)", "reasoningEffort":"high"
    })).await;
    let id = &created["snapshot"]["sessionId"];
    let options = &created["snapshot"]["configOptions"];
    let model = options
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == "model")
        .unwrap();
    assert_eq!(model["currentValue"], "Gemini 3.6 Flash (High)");
    assert_eq!(
        model["choices"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["name"] == "Gemini 3.6 Flash")
            .count(),
        1
    );
    let changed = h
        .call(
            "session.setConfigOption",
            json!({"sessionId":id,"configId":"reasoning_effort","value":"low"}),
        )
        .await;
    assert!(
        changed["configOptions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["id"] == "model" && row["currentValue"] == "Gemini 3.6 Flash (Low)")
    );
    h.call("session.close", json!({"sessionId":id})).await;
    let reopened = h.call("session.open", json!({"sessionId":id})).await;
    assert!(
        reopened["snapshot"]["configOptions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["id"] == "reasoning_effort" && row["currentValue"] == "low")
    );
    let turn = h.start(id, "check selected effort").await;
    h.until(id, |e| completed(e, &turn)).await;
    assert!(
        h.requests()
            .iter()
            .any(|request| request["method"] == "SendUserCascadeMessage"
                && request["body"]["cascadeConfig"]["plannerConfig"]["planModel"]
                    == "MODEL_PLACEHOLDER_M73")
    );
    h.stop().await;
}

#[tokio::test]
async fn live_model_labels_survive_reopen_and_resolve_refreshed_placeholder_ids() {
    let h = Harness::new().await;
    let created = h.create().await;
    let id = &created["snapshot"]["sessionId"];
    let first = h.start(id, "first model").await;
    h.until(id, |e| completed(e, &first)).await;
    let updated = h
        .call(
            "session.setConfigOption",
            json!({"sessionId":id,"configId":"model","value":"Gemini 3.6 Flash (High)"}),
        )
        .await;
    assert!(
        updated["configOptions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["id"] == "model"
                && o["currentValue"] == "Gemini 3.6 Flash (High)"
                && o["changeBehavior"] == "live")
    );
    h.call("session.close", json!({"sessionId":id})).await;
    std::fs::write(h.root.path().join("fixture-models-refreshed"), "").unwrap();
    let opened = h.call("session.open", json!({"sessionId":id})).await;
    assert_eq!(opened["nativeResumed"], true);
    assert!(
        opened["snapshot"]["configOptions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["id"] == "model" && o["currentValue"] == "Gemini 3.6 Flash (High)")
    );
    let second = h.start(id, "second model").await;
    h.until(id, |e| completed(e, &second)).await;
    let calls = h.requests();
    let sends: Vec<_> = calls
        .iter()
        .filter(|q| q["method"] == "SendUserCascadeMessage")
        .collect();
    assert_eq!(sends.len(), 2);
    assert_eq!(
        sends[0]["body"]["cascadeConfig"]["plannerConfig"]["planModel"],
        "MODEL_PLACEHOLDER_M73"
    );
    assert_eq!(
        sends[1]["body"]["cascadeConfig"]["plannerConfig"]["planModel"],
        "MODEL_PLACEHOLDER_M74_REFRESHED"
    );
    assert_eq!(sends[0]["body"]["cascadeId"], sends[1]["body"]["cascadeId"]);
    h.stop().await;
}

fn terminal<'a>(events: &'a [Value], turn: &Value) -> &'a Value {
    events
        .iter()
        .find(|e| e["turnId"] == *turn && e["event"]["type"] == "turn_completed")
        .unwrap()
}

/// What a run *ended* on decides the turn, as recorded from 2.19.1: a tool
/// that failed is a step the model went on from; a run the server could not
/// carry out ends on an error message whose own status is DONE.
#[tokio::test]
async fn a_turn_fails_when_its_run_does_and_not_when_one_tool_did() {
    let h = Harness::new().await;
    let created = h.create().await;
    let id = &created["snapshot"]["sessionId"];

    let recovered = h.start(id, "tool error then answer").await;
    let events = h.until(id, |e| completed(e, &recovered)).await;
    assert_eq!(
        terminal(&events, &recovered)["event"]["status"],
        "completed"
    );
    assert_eq!(
        terminal(&events, &recovered)["event"]["stop_reason"],
        "end_turn"
    );
    let tool = events
        .iter()
        .rfind(|e| e["turnId"] == recovered && e["event"]["type"] == "tool_call")
        .unwrap();
    assert_eq!(tool["event"]["status"], "failed");
    assert!(
        tool["event"]["detail"]["output"]["text"]
            .as_str()
            .unwrap()
            .contains("no such file or directory"),
        "the row says why: {tool}"
    );
    assert!(
        !events
            .iter()
            .any(|e| e["turnId"] == recovered && e["event"]["type"] == "notice"),
        "a failed tool is not announced beside its own row"
    );

    let unavailable = h.start(id, "model error").await;
    let events = h.until(id, |e| completed(e, &unavailable)).await;
    assert_eq!(terminal(&events, &unavailable)["event"]["status"], "failed");
    let said: Vec<_> = events
        .iter()
        .filter(|e| e["turnId"] == unavailable && e["event"]["type"] == "notice")
        .map(|e| e["event"]["text"].as_str().unwrap())
        .collect();
    assert_eq!(
        said,
        ["Agent execution terminated due to error (model unavailable)"]
    );

    let stopped = h.start(id, "run error").await;
    let events = h.until(id, |e| completed(e, &stopped)).await;
    assert_eq!(terminal(&events, &stopped)["event"]["status"], "failed");
    assert_eq!(
        terminal(&events, &stopped)["event"]["stop_reason"],
        "native_error"
    );

    // The conversation is still usable after a failed run.
    let next = h.start(id, "after the failures").await;
    let events = h.until(id, |e| completed(e, &next)).await;
    assert_eq!(terminal(&events, &next)["event"]["status"], "completed");
    h.stop().await;
}

/// As recorded from 2.19.1: a command that outlasts its wait goes to the
/// background and the model ends its run. Its row is still its turn's, and
/// ends when the command does; the run the server then begins by itself, to
/// answer it, is a turn the Agent began.
#[tokio::test]
async fn a_background_command_ends_in_its_own_row_and_the_servers_answer_is_a_turn() {
    let h = Harness::new().await;
    let created = h.create().await;
    let id = &created["snapshot"]["sessionId"];
    let hold = h.root.path().join("fixture-background-hold");
    std::fs::write(&hold, "").unwrap();
    let turn = h.start(id, "background command").await;
    let events = h.until(id, |e| completed(e, &turn)).await;
    assert_eq!(terminal(&events, &turn)["event"]["status"], "completed");
    let row = |events: &[Value]| {
        events
            .iter()
            .rfind(|e| e["turnId"] == turn && e["event"]["type"] == "tool_call")
            .unwrap()["event"]
            .clone()
    };
    assert_eq!(
        row(&events)["status"],
        "in_progress",
        "the command is still running, not failed"
    );
    // The conversation is free meanwhile, as it is in Antigravity itself.
    let between = h.start(id, "while it runs").await;
    let events = h.until(id, |e| completed(e, &between)).await;
    assert_eq!(terminal(&events, &between)["event"]["status"], "completed");
    assert_eq!(row(&events)["status"], "in_progress");

    std::fs::remove_file(&hold).unwrap();
    let events = h
        .until(id, |e| {
            e.iter().any(|e| {
                e["event"]["type"] == "turn_completed"
                    && e["turnId"] != turn
                    && e["turnId"] != between
            })
        })
        .await;
    let finished = row(&events);
    assert_eq!(finished["status"], "completed");
    assert_eq!(finished["detail"]["output"]["text"], "BG_DONE\n");
    assert_eq!(finished["detail"]["exit_code"], 0);
    let begun: Vec<_> = events
        .iter()
        .filter(|e| {
            e["event"]["type"] == "turn_started" && e["turnId"] != turn && e["turnId"] != between
        })
        .collect();
    assert_eq!(begun.len(), 1, "one turn, which the server began");
    assert_eq!(begun[0]["event"]["prompt"], "");
    assert_eq!(
        begun[0]["event"]["origin"],
        json!({"type":"background_task","summary":"Run terminal command finished"})
    );
    let own = &begun[0]["turnId"];
    assert_eq!(terminal(&events, own)["event"]["status"], "completed");
    assert!(events.iter().any(|e| e["turnId"] == *own
        && e["event"]["type"] == "agent_message_chunk"
        && e["event"]["text"] == "It printed BG_DONE."));
    let leaked: Vec<_> = events
        .iter()
        .filter(|e| e.to_string().contains("PRIVATE_TASK_MESSAGE"))
        .collect();
    assert!(leaked.is_empty(), "{leaked:?}");

    // Its steps are counted like any turn's: the conversation rewinds to
    // before the server's own turn, and goes on.
    h.call(
        "session.rewindConversation",
        json!({"sessionId":id,"turnId":own}),
    )
    .await;
    let after = h.start(id, "after the rewind").await;
    let events = h.until(id, |e| completed(e, &after)).await;
    assert_eq!(terminal(&events, &after)["event"]["status"], "completed");
    assert_eq!(
        events
            .iter()
            .filter(|e| e["event"]["type"] == "turn_started")
            .count(),
        4,
        "nothing else began by itself"
    );
    h.stop().await;
}

#[tokio::test]
async fn a_command_still_running_when_its_conversation_closes_is_said_stopped() {
    let h = Harness::new().await;
    let created = h.create().await;
    let id = &created["snapshot"]["sessionId"];
    std::fs::write(h.root.path().join("fixture-background-hold"), "").unwrap();
    let turn = h.start(id, "background command").await;
    h.until(id, |e| completed(e, &turn)).await;
    h.call("session.close", json!({"sessionId":id})).await;
    let events = h.events(id).await;
    let row = events
        .iter()
        .rfind(|e| e["turnId"] == turn && e["event"]["type"] == "tool_call")
        .unwrap();
    assert_eq!(row["event"]["status"], "cancelled");
    h.stop().await;
}

#[tokio::test]
async fn image_input_capability_tracks_model_declarations_and_survives_close() {
    let h = Harness::new().await;
    let created = h.create().await;
    let id = &created["snapshot"]["sessionId"];
    assert_eq!(created["snapshot"]["imageInputSupported"], true);
    std::fs::write(
        h.root.path().join("fixture-model-image-support"),
        r#"{"Gemini 3.6 Flash (Low)":false}"#,
    )
    .unwrap();
    for (model, declared) in [
        ("Gemini 3.6 Flash (High)", Some(true)),
        ("Unavailable measurement", None),
        ("Gemini 3.6 Flash (Low)", Some(false)),
        ("Gemini 3.6 Flash (High)", Some(true)),
    ] {
        h.call(
            "session.setConfigOption",
            json!({"sessionId":id,"configId":"model","value":model}),
        )
        .await;
        let snapshot = h.call("session.snapshot", json!({"sessionId":id})).await;
        assert_eq!(snapshot["acceptsImagePrompts"], true);
        assert_eq!(
            snapshot.get("imageInputSupported"),
            declared.map(Value::Bool).as_ref()
        );
        h.call("session.close", json!({"sessionId":id})).await;
        let saved = h.call("session.inspect", json!({"sessionId":id})).await;
        assert_eq!(
            saved["snapshot"].get("imageInputSupported"),
            declared.map(Value::Bool).as_ref()
        );
        let reopened = h.call("session.open", json!({"sessionId":id})).await;
        assert_eq!(
            reopened["snapshot"].get("imageInputSupported"),
            declared.map(Value::Bool).as_ref()
        );
    }
    h.stop().await;
}

/// Pictures go with the message as the server's own media input, to a model
/// the account's listing says takes them (measured on 2.19.1).
#[tokio::test]
async fn pictures_go_with_the_message_to_a_model_that_takes_them() {
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aEVEAAAAASUVORK5CYII=";
    let h = Harness::new().await;
    let created = h.create().await;
    assert_eq!(created["snapshot"]["acceptsImagePrompts"], true);
    assert_eq!(created["snapshot"]["imageInputSupported"], true);
    let id = &created["snapshot"]["sessionId"];
    let picture =
        json!({"type":"image","name":"shot.png","media_type":"image/png","data_base64":PNG});
    let turn = h
        .call(
            "turn.start",
            json!({"sessionId":id,"prompt":"What is in this picture?","attachments":[picture]}),
        )
        .await["turnId"]
        .clone();
    let events = h.until(id, |e| completed(e, &turn)).await;
    assert_eq!(terminal(&events, &turn)["event"]["status"], "completed");
    let requests = h.requests();
    let sent = requests
        .iter()
        .rfind(|q| q["method"] == "SendUserCascadeMessage")
        .unwrap();
    assert_eq!(
        sent["body"]["media"],
        json!([{"mimeType":"image/png","inlineData":PNG}])
    );
    assert_eq!(
        sent["body"]["items"],
        json!([{"text":"What is in this picture?"}])
    );
    assert!(
        sent["body"].get("images").is_none(),
        "the field 2.19.1 ignores"
    );

    // A model the listing does not say takes pictures is told so, unsent.
    h.call(
        "session.setConfigOption",
        json!({"sessionId":id,"configId":"model","value":"Unavailable measurement"}),
    )
    .await;
    let refused = h
        .rpc
        .call(
            "turn.start",
            json!({"sessionId":id,"prompt":"And this one?","attachments":[picture]}),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(refused.contains("does not take pictures"), "{refused}");
    assert_eq!(
        h.requests()
            .iter()
            .filter(|q| q["method"] == "SendUserCascadeMessage")
            .count(),
        1
    );
    h.stop().await;
}

/// Recorded from 2.19.1 on 2026-10-07, after the user asked the installed
/// 1.9.0 for a picture and saw none: the server keeps the picture as a file in
/// the conversation's own folder and names it by URI, with no bytes in the
/// step. The row is the picture, copied once however often the step is sent.
#[tokio::test]
async fn a_generated_picture_is_shown_from_the_conversations_own_folder_and_no_other() {
    let h = Harness::new().await;
    let created = h.create().await;
    let id = &created["snapshot"]["sessionId"];

    let turn = h.start(id, "generate image").await;
    let events = h.until(id, |e| completed(e, &turn)).await;
    assert_eq!(terminal(&events, &turn)["event"]["status"], "completed");
    let rows: Vec<_> = events
        .iter()
        .filter(|e| e["turnId"] == turn && e["event"]["type"] == "tool_call")
        .collect();
    assert!(
        rows.iter()
            .all(|row| row["event"]["detail"]["type"] == "generated_media"),
        "a picture from the moment it is asked for: {rows:?}"
    );
    assert_eq!(rows[0]["event"]["status"], "pending");
    assert_eq!(rows[0]["event"]["detail"]["prompt"], "A plain red circle");
    assert!(rows[0]["event"]["detail"].get("images").is_none());
    let done = rows.last().unwrap();
    assert_eq!(done["event"]["status"], "completed");
    assert_eq!(done["event"]["title"], "Red circle image");
    let image = &done["event"]["detail"]["images"][0];
    assert_eq!(image["type"], "stored", "{done}");
    assert_eq!(image["mimeType"], "image/png");
    let stored: Vec<_> = rows
        .iter()
        .filter_map(|row| row["event"]["detail"]["images"][0]["imageId"].as_str())
        .collect();
    assert!(
        stored.iter().all(|id| *id == stored[0]),
        "one copy for every revision of the step: {stored:?}"
    );
    let read = h
        .call(
            "session.readToolImage",
            json!({"sessionId":id,"imageId":image["imageId"]}),
        )
        .await;
    assert_eq!(read["byteLen"], image["byteLen"]);
    assert!(
        read["dataBase64"]
            .as_str()
            .unwrap()
            .starts_with("iVBORw0KGgo")
    );

    // A URI that names a file anywhere else is not followed.
    let elsewhere = h.start(id, "image elsewhere").await;
    let events = h.until(id, |e| completed(e, &elsewhere)).await;
    let row = events
        .iter()
        .rfind(|e| e["turnId"] == elsewhere && e["event"]["type"] == "tool_call")
        .unwrap();
    assert_eq!(row["event"]["status"], "completed");
    assert_eq!(
        row["event"]["detail"]["images"],
        json!([{"type":"unavailable","reason":"invalid_data","count":1}])
    );
    h.stop().await;
}

/// Recorded from `/plan` on 2.19.1, 2026-10-07: the plan is a file in the
/// conversation's own folder, marked as a document for the person with a
/// request for their word, and the run ends there. The row is the document.
#[tokio::test]
async fn a_plan_written_for_review_is_shown_as_the_document_it_is() {
    let h = Harness::new().await;
    let created = h.create().await;
    let id = &created["snapshot"]["sessionId"];
    let turn = h.start(id, "write plan").await;
    let events = h.until(id, |e| completed(e, &turn)).await;
    assert_eq!(terminal(&events, &turn)["event"]["status"], "completed");
    let rows: Vec<_> = events
        .iter()
        .filter(|e| e["turnId"] == turn && e["event"]["type"] == "tool_call")
        .collect();
    let plan = &rows[0]["event"];
    assert_eq!(
        plan["title"],
        "Create implementation plan for adding notes.txt"
    );
    assert_eq!(plan["detail"]["type"], "artifact", "{plan}");
    assert_eq!(plan["detail"]["name"], "fixture_plan.md");
    assert_eq!(plan["detail"]["summary"], "Plan to add notes.txt.");
    assert_eq!(plan["detail"]["review"], true);
    assert_eq!(
        plan["detail"]["content"]["text"],
        "## Goal\n\nAdd `notes.txt`.\n\n- [ ] Create the file\n"
    );
    // A file of the workspace written beside it stays a file change.
    let note = &rows[1]["event"];
    assert_eq!(note["detail"]["type"], "file_changes", "{note}");
    assert!(note["detail"].get("content").is_none());
    let diff = events
        .iter()
        .find(|e| e["turnId"] == turn && e["event"]["type"] == "turn_diff_updated")
        .unwrap();
    let text = diff["event"]["diff"]["text"].as_str().unwrap();
    assert!(text.contains("notes.txt") && text.contains("+native note"));
    assert!(!text.contains("fixture_plan.md") && !text.contains("private plan"));
    h.stop().await;
}

/// Measured on 2.19.1, 2026-10-07: a conversation's whole record grows by
/// some 45 KB a turn, and the first frame a subscriber is sent by 9 KB a step.
/// Until 1.9.0 both were refused past 16 MiB, and the record was read before
/// every turn: a few hundred turns in, the conversation could not be opened,
/// and its user was offered a new one in its place.
#[tokio::test]
async fn a_long_conversation_opens_and_its_turns_do_not_read_it_whole() {
    let h = Harness::new().await;
    let created = h.create().await;
    let id = &created["snapshot"]["sessionId"];
    let first = h.start(id, "hello").await;
    h.until(id, |e| completed(e, &first)).await;
    h.call("session.close", json!({"sessionId":id})).await;

    // Its record and its first frame are now 20 MiB each.
    std::fs::write(h.root.path().join("fixture-long-conversation"), "").unwrap();
    let opened = h.call("session.open", json!({"sessionId":id})).await;
    assert_eq!(opened["snapshot"]["runtime"], "ready", "{opened}");
    let whole = |h: &Harness| {
        h.requests()
            .iter()
            .filter(|q| q["method"] == "GetCascadeTrajectory")
            .count()
    };
    let read_to_open = whole(&h);
    for prompt in ["again", "and again"] {
        let turn = h.start(id, prompt).await;
        let events = h.until(id, |e| completed(e, &turn)).await;
        assert_eq!(terminal(&events, &turn)["event"]["status"], "completed");
    }
    assert_eq!(
        whole(&h),
        read_to_open,
        "a turn asks where the conversation stands, not for all of it"
    );
    // The listing is what told it: a server without one is still read whole.
    std::fs::write(h.root.path().join("fixture-no-listing"), "").unwrap();
    let turn = h.start(id, "once more").await;
    let events = h.until(id, |e| completed(e, &turn)).await;
    assert_eq!(terminal(&events, &turn)["event"]["status"], "completed");
    assert!(whole(&h) > read_to_open);
    h.stop().await;
}

/// Recorded from `/boost` on 2.19.1, 2026-10-07: a subagent is a conversation
/// of its own. The model starts it and ends its run; minutes later the
/// subagent's word comes back and the server begins the parent's answer.
#[tokio::test]
async fn a_delegation_says_who_and_what_and_the_answer_to_its_report_is_a_turn() {
    let h = Harness::new().await;
    let created = h.create().await;
    let id = &created["snapshot"]["sessionId"];
    let turn = h.start(id, "delegate").await;
    // The row is the subagent's too: it ends when the subagent has said its
    // last words, which is after its report was answered
    // (`antigravity_server_subagents`).
    let events = h
        .until(id, |e| {
            e.iter()
                .filter(|e| e["event"]["type"] == "turn_completed")
                .count()
                == 2
                && e.iter().any(|e| {
                    e["turnId"] == turn
                        && e["event"]["type"] == "tool_call"
                        && e["event"]["status"] == "completed"
                })
        })
        .await;
    assert_eq!(terminal(&events, &turn)["event"]["status"], "completed");
    let row = events
        .iter()
        .rfind(|e| e["turnId"] == turn && e["event"]["type"] == "tool_call")
        .unwrap();
    assert_eq!(row["event"]["title"], "Delegate task to DeepCoder");
    assert_eq!(row["event"]["kind"], "agent");
    assert_eq!(row["event"]["status"], "completed");
    assert_eq!(
        row["event"]["detail"]["input"]["text"],
        "DeepCoder (Coder)\nTask: create boost.txt containing hi."
    );
    let begun: Vec<_> = events
        .iter()
        .filter(|e| e["event"]["type"] == "turn_started" && e["turnId"] != turn)
        .collect();
    assert_eq!(begun.len(), 1, "the report's answer, once");
    assert_eq!(
        begun[0]["event"]["origin"],
        json!({"type":"background_task","summary":"Message from Coder (DeepCoder)"})
    );
    let answered = &begun[0]["turnId"];
    assert!(events.iter().any(|e| e["turnId"] == *answered
        && e["event"]["type"] == "agent_message_chunk"
        && e["event"]["text"] == "The subagent created boost.txt."));
    let all = serde_json::to_string(&events).unwrap();
    assert!(
        !all.contains("PRIVATE_SUBAGENT_REPORT") && !all.contains("private-subagent-log"),
        "the report is the model's to read, and the log's place is not shown"
    );
    h.stop().await;
}

#[tokio::test]
async fn words_after_a_slash_that_name_no_command_are_sent_as_written() {
    let h = Harness::new().await;
    let created = h.create().await;
    let id = &created["snapshot"]["sessionId"];
    for prompt in ["/home/me/notes.md what is this file?", "/nonesuch please"] {
        let turn = h.start(id, prompt).await;
        let events = h.until(id, |e| completed(e, &turn)).await;
        assert_eq!(terminal(&events, &turn)["event"]["status"], "completed");
        let requests = h.requests();
        let sent = requests
            .iter()
            .rfind(|q| q["method"] == "SendUserCascadeMessage")
            .unwrap();
        assert_eq!(sent["body"]["items"], json!([{"text": prompt}]));
    }
    h.stop().await;
}

#[tokio::test]
async fn a_signed_out_server_says_so_instead_of_naming_a_missing_model() {
    let h = Harness::new().await;
    std::fs::write(h.root.path().join("fixture-signed-out"), "").unwrap();
    let workspace = h.root.path().join("signed-out");
    std::fs::create_dir(&workspace).unwrap();
    let error = h
        .rpc
        .call(
            "session.create",
            json!({"agent":"antigravity","transport":"antigravity_server","workspacePath":workspace,"model":"Gemini 3.6 Flash (Low)"}),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("not signed in"), "{error}");
    assert!(
        !h.requests()
            .iter()
            .any(|q| matches!(q["method"].as_str(), Some("CreateProject" | "StartCascade"))),
        "nothing is created for a conversation that cannot run"
    );
    h.stop().await;
}

#[tokio::test]
async fn a_saved_model_that_is_gone_moves_on_and_an_old_id_still_names_its_model() {
    let h = Harness::new().await;
    let workspace = h.root.path().join("models");
    std::fs::create_dir(&workspace).unwrap();
    // The id a preference saved for the CLI holds names the same model.
    let created = h
        .call(
            "session.create",
            json!({"agent":"antigravity","transport":"antigravity_server","workspacePath":workspace,"model":"gemini-3.6-flash-high"}),
        )
        .await;
    let id = &created["snapshot"]["sessionId"];
    let model = |snapshot: &Value| {
        snapshot["configOptions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["id"] == "model")
            .unwrap()["currentValue"]
            .clone()
    };
    assert_eq!(model(&created["snapshot"]), "Gemini 3.6 Flash (High)");
    h.call("session.close", json!({"sessionId":id})).await;

    std::fs::write(
        h.root.path().join("fixture-model-retired"),
        "Gemini 3.6 Flash (High)",
    )
    .unwrap();
    let opened = h.call("session.open", json!({"sessionId":id})).await;
    assert_eq!(opened["nativeResumed"], true);
    assert_eq!(model(&opened["snapshot"]), "Gemini 3.6 Flash (Low)");
    let events = h
        .until(id, |e| e.iter().any(|e| e["event"]["type"] == "notice"))
        .await;
    assert!(events.iter().any(|e| {
        e["event"]["text"]
            .as_str()
            .is_some_and(|text| text.contains("no longer offers Gemini 3.6 Flash (High)"))
    }));
    // A model asked for by name is never replaced by another.
    assert!(
        h.rpc
            .call(
                "session.setConfigOption",
                json!({"sessionId":id,"configId":"model","value":"Gemini 3.6 Flash (High)"}),
            )
            .await
            .is_err()
    );
    h.stop().await;
}

#[tokio::test]
async fn deleting_a_conversation_removes_only_its_private_project_and_native_history() {
    let h = Harness::new().await;
    let kept = h.create().await;
    let created = h.create().await;
    let id = &created["snapshot"]["sessionId"];
    let turn = h.start(id, "before deletion").await;
    h.until(id, |e| completed(e, &turn)).await;
    let files = |prefix: &str| {
        let mut names: Vec<_> = std::fs::read_dir(h.root.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(prefix))
            .collect();
        names.sort();
        names
    };
    assert_eq!(files("fixture-project-").len(), 2);
    assert_eq!(files("fixture-cascade-").len(), 2);
    assert_eq!(
        h.call("session.delete", json!({"sessionId":id})).await["deleted"],
        true
    );
    timeout(Duration::from_secs(10), async {
        while files("fixture-project-").len() != 1 {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("the deleted conversation's project goes with it");
    // 2.22.0's DeleteProject removes the native history as well. The adapter
    // uses the verified private project, never an unrelated cascade identity.
    assert_eq!(files("fixture-cascade-").len(), 1);
    assert!(
        !h.requests()
            .iter()
            .any(|q| q["method"] == "DeleteCascadeTrajectory")
    );
    // The other conversation's project is untouched and it still works.
    let other = &kept["snapshot"]["sessionId"];
    let turn = h.start(other, "still here").await;
    let events = h.until(other, |e| completed(e, &turn)).await;
    assert_eq!(terminal(&events, &turn)["event"]["status"], "completed");
    h.stop().await;
}

#[tokio::test]
async fn stopping_a_run_the_server_already_ended_is_not_an_error() {
    let h = Harness::new().await;
    let created = h.create().await;
    let id = &created["snapshot"]["sessionId"];
    let turn = h.start(id, "idle without notice").await;
    h.until(id, |e| {
        e.iter()
            .any(|e| e["turnId"] == turn && e["event"]["type"] == "turn_started")
    })
    .await;
    let cancelled = h
        .call("turn.cancel", json!({"sessionId":id,"turnId":turn}))
        .await;
    assert_eq!(cancelled["cancelled"], true);
    let events = h.until(id, |e| completed(e, &turn)).await;
    assert_eq!(terminal(&events, &turn)["event"]["status"], "cancelled");
    let next = h.start(id, "after the stop").await;
    let events = h.until(id, |e| completed(e, &next)).await;
    assert_eq!(terminal(&events, &next)["event"]["status"], "completed");
    h.stop().await;
}

#[tokio::test]
async fn accepted_send_and_stream_failures_stop_the_owned_native_invocation_without_replay() {
    for prompt in ["accepted send failure", "stream fault"] {
        let h = Harness::new().await;
        let created = h.create().await;
        let id = &created["snapshot"]["sessionId"];
        let failed = h.start(id, prompt).await;
        let events = h.until(id, |e| completed(e, &failed)).await;
        let terminal = events
            .iter()
            .find(|e| e["turnId"] == failed && e["event"]["type"] == "turn_completed")
            .unwrap();
        assert_eq!(terminal["event"]["status"], "failed");
        assert!(
            !events
                .iter()
                .any(|e| e.to_string().contains("private error"))
        );
        let calls = h.requests();
        let start = calls
            .iter()
            .find(|q| q["method"] == "StartCascade")
            .unwrap();
        let cancel = calls
            .iter()
            .find(|q| q["method"] == "CancelCascadeInvocation")
            .unwrap();
        assert_eq!(cancel["body"]["cascadeId"], start["body"]["cascadeId"]);
        assert_eq!(cancel["body"]["killBackgroundTasks"], true);
        let next = h.start(id, "next after failure").await;
        h.until(id, |e| completed(e, &next)).await;
        assert_eq!(
            h.requests()
                .iter()
                .filter(|q| q["method"] == "SendUserCascadeMessage")
                .count(),
            2
        );
        assert_eq!(
            h.requests()
                .iter()
                .filter(|q| q["method"] == "StartCascade")
                .count(),
            1
        );
        h.stop().await;
    }
}

#[tokio::test]
async fn session_export_returns_the_same_safe_markdown_for_a_closed_conversation() {
    let h = Harness::new().await;
    let created = h.create().await;
    let id = &created["snapshot"]["sessionId"];
    let sent = h
        .start(
            id,
            "Export this sample with API_KEY=synthetic-export-secret",
        )
        .await;
    h.until(id, |events| completed(events, &sent)).await;
    let text = h.call("session.export", json!({"sessionId":id})).await;
    assert_eq!(text["kind"], "text");
    assert_eq!(text["historyComplete"], true);
    let markdown = text["markdown"].as_str().unwrap();
    assert!(markdown.contains("Export this sample with API_KEY=[redacted]"));
    assert!(!markdown.contains("synthetic-export-secret"));
    h.call("session.close", json!({"sessionId":id})).await;
    let path = h.root.path().join("my conversation.md");
    let file = h
        .call("session.export", json!({"sessionId":id, "path":path}))
        .await;
    assert_eq!(file["kind"], "file");
    assert_eq!(file["path"], path.to_str().unwrap());
    assert_eq!(file["bytes"], markdown.len());
    assert_eq!(std::fs::read_to_string(path).unwrap(), markdown);
    h.stop().await;
}

#[tokio::test]
async fn composer_shell_uses_the_workspace_and_carries_approved_output_after_reopen() {
    let h = Harness::new().await;
    let created = h.create_mode(Some("ask")).await;
    let id = &created["snapshot"]["sessionId"];
    let cwd = created["snapshot"]["workspacePath"].as_str().unwrap();
    let marker = std::path::Path::new(cwd).join("marker.txt");
    let command = h
        .start(
            id,
            "! printf SYNCHORD_BANG > marker.txt && cat marker.txt && exit 7",
        )
        .await;
    let request = h.request().await;
    assert_eq!(request.method, "approval.request");
    assert_eq!(request.params["sessionId"], *id);
    assert_eq!(request.params["turnId"], command);
    assert_eq!(request.params["detail"]["tool"]["cwd"], cwd);
    assert!(!marker.exists());
    h.rpc
        .respond_success(request.id, json!({"optionId":"accept"}))
        .await
        .unwrap();
    let events = h.until(id, |events| completed(events, &command)).await;
    assert_eq!(std::fs::read_to_string(&marker).unwrap(), "SYNCHORD_BANG");
    assert!(events.iter().any(|event| event["turnId"] == command
        && event["event"]["type"] == "tool_call"
        && event["event"]["status"] == "failed"
        && event["event"]["detail"]["exit_code"] == 7
        && event["event"]["detail"]["output"]["text"] == "SYNCHORD_BANG"));
    assert!(
        !h.requests()
            .iter()
            .any(|row| row["method"] == "SendUserCascadeMessage")
    );
    h.call("session.close", json!({"sessionId":id})).await;
    h.call("session.open", json!({"sessionId":id})).await;
    let next = h.start(id, "hello").await;
    h.until(id, |events| completed(events, &next)).await;
    let last = h.start(id, "hello again").await;
    h.until(id, |events| completed(events, &last)).await;
    let requests = h.requests();
    let sends: Vec<_> = requests
        .iter()
        .filter(|row| row["method"] == "SendUserCascadeMessage")
        .collect();
    assert_eq!(sends.len(), 2);
    assert_eq!(sends[0]["body"]["items"][0]["text"], "hello");
    assert!(
        sends[0]["body"]["items"][1]["text"]
            .as_str()
            .unwrap()
            .contains("\"exitCode\":7")
    );
    assert!(
        sends[0]["body"]["items"][1]["text"]
            .as_str()
            .unwrap()
            .contains("SYNCHORD_BANG")
    );
    assert_eq!(sends[1]["body"]["items"].as_array().unwrap().len(), 1);
    h.stop().await;
}

#[tokio::test]
async fn composer_shell_refusal_and_full_access_use_the_desktop_approval_boundary() {
    let h = Harness::new().await;
    let created = h.create_mode(Some("ask")).await;
    let id = &created["snapshot"]["sessionId"];
    let cwd = created["snapshot"]["workspacePath"].as_str().unwrap();
    let command = h.start(id, "! touch denied.txt").await;
    let request = h.request().await;
    assert_eq!(request.params["turnId"], command);
    h.rpc
        .respond_success(request.id, json!({"optionId":"decline"}))
        .await
        .unwrap();
    let events = h.until(id, |events| completed(events, &command)).await;
    assert!(events.iter().any(|event| event["turnId"] == command
        && event["event"]["type"] == "turn_completed"
        && event["event"]["stop_reason"] == "shell_approval_refused"));
    assert!(!std::path::Path::new(cwd).join("denied.txt").exists());
    let stopped = h.start(id, "! touch cancelled.txt").await;
    let request = h.request().await;
    assert_eq!(request.params["turnId"], stopped);
    h.call("turn.cancel", json!({"sessionId":id,"turnId":stopped}))
        .await;
    h.until(id, |events| completed(events, &stopped)).await;
    assert!(!std::path::Path::new(cwd).join("cancelled.txt").exists());

    let full = h.create_mode(Some("full-access")).await;
    let id = &full["snapshot"]["sessionId"];
    let cwd = full["snapshot"]["workspacePath"].as_str().unwrap();
    let command = h.start(id, "! touch own.txt").await;
    let events = h.until(id, |events| completed(events, &command)).await;
    assert!(std::path::Path::new(cwd).join("own.txt").exists());
    assert!(
        !events
            .iter()
            .any(|event| event["event"]["type"] == "approval_requested")
    );
    h.stop().await;
}

#[tokio::test]
async fn a_one_turn_model_replaces_only_that_send() {
    let h = Harness::new().await;
    let created = h.create().await;
    let id = &created["snapshot"]["sessionId"];
    let override_model = "Gemini 3.6 Flash (High)";
    for (prompt, status) in [
        ("hello", "completed"),
        ("one-turn model failure", "failed"),
        ("wait for cancel", "cancelled"),
    ] {
        let turn = h
            .call(
                "turn.start",
                json!({
                    "sessionId":id,"prompt":prompt,"modelForTurn":override_model,
                }),
            )
            .await["turnId"]
            .clone();
        if status == "cancelled" {
            let mut cancelled = false;
            for _ in 0..20 {
                if let Ok(Ok(reply)) = timeout(
                    Duration::from_secs(5),
                    h.rpc
                        .call("turn.cancel", json!({"sessionId":id,"turnId":turn})),
                )
                .await
                    && reply["cancelled"] == true
                {
                    cancelled = true;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            assert!(cancelled);
        }
        let events = h.until(id, |events| completed(events, &turn)).await;
        assert!(events.iter().any(|event| event["turnId"] == turn
            && event["event"]["type"] == "turn_completed"
            && event["event"]["status"] == status));
        assert!(events.iter().any(|event| event["turnId"] == turn
            && event["event"]
                == json!({"type":"turn_model_selected","modelForTurn":override_model})));
        let snapshot = h.call("session.snapshot", json!({"sessionId":id})).await;
        assert!(
            snapshot["configOptions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|option| option["id"] == "model"
                    && option["currentValue"] == "Gemini 3.6 Flash (Low)")
        );
        let next = h.start(id, "hello").await;
        h.until(id, |events| completed(events, &next)).await;
    }
    let requests = h.requests();
    let sends: Vec<_> = requests
        .iter()
        .filter(|r| r["method"] == "SendUserCascadeMessage")
        .collect();
    assert_eq!(sends.len(), 6);
    for pair in sends.as_chunks::<2>().0 {
        let first = &pair[0]["body"];
        let second = &pair[1]["body"];
        assert_eq!(
            first["cascadeConfig"]["plannerConfig"]["planModel"],
            "MODEL_PLACEHOLDER_M74"
        );
        assert_eq!(
            second["cascadeConfig"]["plannerConfig"]["planModel"],
            "MODEL_PLACEHOLDER_M73"
        );
        assert_eq!(first["cascadeId"], second["cascadeId"]);
    }
    h.stop().await;
}

#[tokio::test]
async fn failed_native_cancel_rolls_back_the_flag_and_the_original_turn_can_complete() {
    let h = Harness::new().await;
    let created = h.create().await;
    let id = &created["snapshot"]["sessionId"];
    let turn = h.start(id, "wait for cancel").await;
    h.until(id, |e| {
        e.iter()
            .any(|e| e["turnId"] == turn && e["event"]["type"] == "turn_started")
    })
    .await;
    std::fs::write(h.root.path().join("fixture-cancel-fails"), "").unwrap();
    assert!(
        timeout(
            Duration::from_secs(5),
            h.rpc
                .call("turn.cancel", json!({"sessionId":id,"turnId":turn}))
        )
        .await
        .expect("cancel errors must answer the RPC")
        .is_err()
    );
    h.call(
        "turn.steer",
        json!({"sessionId":id,"turnId":turn,"prompt":"finish instead"}),
    )
    .await;
    let events = h.until(id, |e| completed(e, &turn)).await;
    let terminal = events
        .iter()
        .find(|e| e["turnId"] == turn && e["event"]["type"] == "turn_completed")
        .unwrap();
    assert_eq!(terminal["event"]["status"], "completed");
    h.stop().await;
}

#[tokio::test]
async fn discovery_offers_only_the_desktop_server_even_when_missing_and_cli_is_installed() {
    for installed in [true, false] {
        let h = Harness::with_server(installed).await;
        let agents = h.call("agent.list", json!({})).await;
        let agent = agents["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == "antigravity")
            .unwrap();
        assert_eq!(agent["available"], installed);
        let routes = agent["transports"].as_array().unwrap();
        assert_eq!(routes.len(), 1);
        assert_eq!(routes[0]["id"], "antigravity_server");
        assert_eq!(routes[0]["preferred"], true);
        assert_eq!(routes[0]["available"], installed);
        assert_eq!(
            agent["reasoningEfforts"],
            if installed {
                json!(["low", "high"])
            } else {
                json!([])
            }
        );
        if installed {
            assert!(
                agent["models"]
                    .as_array()
                    .unwrap()
                    .contains(&json!("Gemini 3.6 Flash (Low)"))
            );
            let created = h.create().await;
            assert_eq!(created["snapshot"]["transport"], "antigravity_server");
        }
        assert!(h.rpc.call("session.create", json!({"agent":"antigravity", "transport":"native", "workspacePath":h.root.path()})).await.unwrap_err().to_string().contains("retired"));
        h.stop().await;
    }
}

#[tokio::test]
async fn native_scope_items_execute_selected_and_typed_commands_without_exposing_expansion() {
    let h = Harness::new().await;
    let created = h.create().await;
    assert_eq!(created["snapshot"]["acceptsTurnSteering"], true);
    assert_eq!(created["snapshot"]["rewindsConversation"], true);
    let id = &created["snapshot"]["sessionId"];
    let catalog = h.call("session.skills", json!({"sessionId":id})).await;
    assert!(!catalog.to_string().contains("PRIVATE_"));
    let skill = catalog["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["invocation"]["name"] == "fixture-skill")
        .unwrap();
    assert_eq!(skill["invocation"]["kind"], "skill");
    assert_eq!(skill["invocation"]["reference"]["sessionId"], *id);
    let turn=h.call("turn.start",json!({"sessionId":id,"prompt":"skill arguments","skill":skill["invocation"]["reference"]})).await["turnId"].clone();
    h.until(id, |e| completed(e, &turn)).await;
    let typed = h.start(id, "/plan consider it").await;
    let events = h.until(id, |e| completed(e, &typed)).await;
    assert!(
        events
            .iter()
            .any(|e| e["turnId"] == typed && e["event"]["skill"]["name"] == "plan")
    );
    let requests = h.requests();
    let sends: Vec<_> = requests
        .iter()
        .filter(|q| q["method"] == "SendUserCascadeMessage")
        .collect();
    assert_eq!(sends.len(), 2);
    assert_eq!(
        sends[0]["body"]["items"][0]["item"]["slashCommand"]["info"]["name"],
        "fixture-skill"
    );
    assert_eq!(sends[0]["body"]["items"][1]["text"], "skill arguments");
    assert_eq!(
        sends[1]["body"]["items"][0]["item"]["slashCommand"]["info"]["name"],
        "plan"
    );
    std::fs::write(h.root.path().join("fixture-commands-removed"), "").unwrap();
    assert!(
        h.rpc
            .call(
                "turn.start",
                json!({"sessionId":id,"prompt":"stale","skill":skill["invocation"]["reference"]})
            )
            .await
            .is_err()
    );
    assert_eq!(
        h.requests()
            .iter()
            .filter(|q| q["method"] == "SendUserCascadeMessage")
            .count(),
        2
    );
    h.stop().await;
}

#[tokio::test]
async fn historical_forks_keep_coordinates_and_private_modes_and_rewind_keeps_files() {
    let h = Harness::new().await;
    let created = h.create().await;
    let id = &created["snapshot"]["sessionId"];
    let first = h.start(id, "first boundary").await;
    h.until(id, |e| completed(e, &first)).await;
    let second = h.start(id, "second boundary").await;
    h.until(id, |e| completed(e, &second)).await;
    let native = h
        .requests()
        .into_iter()
        .find(|q| q["method"] == "StartCascade")
        .unwrap()["body"]["cascadeId"]
        .clone();
    let fork = h
        .call("session.fork", json!({"sessionId":id,"turnId":first}))
        .await["session"]
        .clone();
    assert_eq!(fork["transport"], "antigravity_server");
    let child = &fork["sessionId"];
    let state: Value =
        serde_json::from_slice(&std::fs::read(h.root.path().join("state/state.json")).unwrap())
            .unwrap();
    let child_native = state["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["sessionId"] == *child)
        .unwrap()["nativeSessionId"]
        .clone();
    assert_ne!(child_native, native);
    let anchors_dir = h.root.path().join("state/antigravity-turns");
    let child_anchors: Value = std::fs::read_dir(&anchors_dir)
        .unwrap()
        .map(|p| {
            serde_json::from_slice::<Value>(&std::fs::read(p.unwrap().path()).unwrap()).unwrap()
        })
        .find(|v| v["cascadeId"] == child_native)
        .unwrap();
    assert_eq!(child_anchors["turns"].as_array().unwrap().len(), 1);
    assert_eq!(child_anchors["turns"][0]["turnId"], first);
    assert_eq!(child_anchors["grants"], json!([]));
    let opened = h.call("session.open", json!({"sessionId":child})).await;
    assert_eq!(opened["nativeResumed"], true);
    assert_eq!(opened["snapshot"]["turns"].as_array().unwrap().len(), 1);
    h.call(
        "session.setConfigOption",
        json!({"sessionId":child,"configId":"permission_mode","value":"ask"}),
    )
    .await;
    let source: Value = serde_json::from_slice(
        &std::fs::read(
            h.root
                .path()
                .join(format!("fixture-project-{}.json", native.as_str().unwrap())),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        source["settings"]["permissionPreset"],
        "AGENT_PERMISSION_PRESET_TURBO"
    );
    let kept = h.root.path().join("keep-file.txt");
    std::fs::write(&kept, "KEEP").unwrap();
    h.call("session.close", json!({"sessionId":child})).await;
    h.call("session.open", json!({"sessionId":child})).await;
    let rewind = h
        .call(
            "session.rewindConversation",
            json!({"sessionId":child,"turnId":first}),
        )
        .await;
    assert_eq!(rewind["prefill"], "first boundary");
    assert_eq!(std::fs::read_to_string(kept).unwrap(), "KEEP");
    let child_native = child_native.as_str().unwrap();
    let trajectory: Value = serde_json::from_slice(
        &std::fs::read(
            h.root
                .path()
                .join(format!("fixture-cascade-{child_native}.json")),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(trajectory["numTotalSteps"], 0);
    assert_eq!(
        trajectory["trajectory"]["metadata"]["projectId"],
        child_native
    );
    assert!(
        h.events(child)
            .await
            .iter()
            .any(|e| e["event"]["type"] == "conversation_rewound")
    );
    let next = h.start(child, "after rewind").await;
    h.until(child, |e| completed(e, &next)).await;
    assert!(
        h.rpc
            .call(
                "session.rewindConversation",
                json!({"sessionId":child,"turnId":first})
            )
            .await
            .is_err()
    );
    let requests = h.requests();
    assert!(
        requests
            .iter()
            .any(|q| q["method"] == "ForkConversation" && q["body"]["forkAtStepIndex"] == 2)
    );
    assert!(requests.iter().any(|q| q["method"] == "RevertToCascadeStep"
        && q["body"]["stepIndex"] == -1
        && q["body"]["conversationOnly"] == true));
    h.stop().await;
}

#[tokio::test]
async fn steering_stays_in_the_owned_turn_and_history_mutations_refuse_running_turns() {
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aEVEAAAAASUVORK5CYII=";
    let h = Harness::new().await;
    let created = h.create().await;
    let id = &created["snapshot"]["sessionId"];
    let turn = h.start(id, "wait for cancel").await;
    h.until(id, |e| {
        e.iter().any(|e| e["event"]["type"] == "turn_started")
    })
    .await;
    assert!(
        h.rpc
            .call("session.fork", json!({"sessionId":id}))
            .await
            .is_err()
    );
    assert!(
        h.rpc
            .call(
                "session.rewindConversation",
                json!({"sessionId":id,"turnId":turn})
            )
            .await
            .is_err()
    );
    let wrong = uuid::Uuid::new_v4().to_string();
    assert_eq!(
        h.call(
            "turn.steer",
            json!({"sessionId":id,"turnId":wrong,"prompt":"wrong"})
        )
        .await["accepted"],
        false
    );
    assert_eq!(
        h.call(
            "turn.steer",
            json!({"sessionId":id,"turnId":turn,"prompt":"steer the answer",
                "attachments":[{"type":"image","name":"shot.png","media_type":"image/png","data_base64":PNG}]})
        )
        .await["accepted"],
        true
    );
    let events = h.until(id, |e| completed(e, &turn)).await;
    assert_eq!(
        events
            .iter()
            .filter(|e| e["event"]["type"] == "turn_started")
            .count(),
        1
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| e["event"]["type"] == "turn_completed")
            .count(),
        1
    );
    let steered: Vec<_> = events
        .iter()
        .filter(|e| e["event"]["type"] == "turn_steered")
        .collect();
    assert_eq!(steered.len(), 1);
    assert_eq!(steered[0]["turnId"], turn);
    assert_eq!(
        steered[0]["event"]["attachments"][0]["image"]["type"],
        "stored"
    );
    assert!(
        h.requests()
            .iter()
            .any(|q| q["method"] == "SendUserCascadeMessage"
                && q["body"]["media"] == json!([{"mimeType":"image/png","inlineData":PNG}])
                && q["body"]["deliveryStrategy"] == "MESSAGE_DELIVERY_STRATEGY_NEXT_INVOCATION")
    );
    assert!(!h.requests().iter().any(|q| matches!(
        q["method"].as_str(),
        Some("ForkConversation" | "RevertToCascadeStep")
    )));
    h.stop().await;
}

#[tokio::test]
async fn independent_conversations_share_a_process_and_project_steps_once() {
    let h = Harness::new().await;
    let (a, b) = tokio::join!(h.create(), h.create());
    assert_eq!(a["snapshot"]["transport"], "antigravity_server");
    let a = &a["snapshot"]["sessionId"];
    let b = &b["snapshot"]["sessionId"];
    let (ta, tb) = tokio::join!(h.start(a, "first"), h.start(b, "second"));
    let ea = h.until(a, |e| completed(e, &ta)).await;
    let eb = h.until(b, |e| completed(e, &tb)).await;
    for events in [&ea, &eb] {
        let text = events
            .iter()
            .filter(|e| e["event"]["type"] == "agent_message_chunk")
            .map(|e| e["event"]["text"].as_str().unwrap())
            .collect::<String>();
        assert_eq!(text, "Hello fixture");
        assert!(
            events
                .iter()
                .any(|e| e["event"]["type"] == "agent_thought_chunk")
        );
        assert!(
            events
                .iter()
                .any(|e| e["event"]["detail"]["output"]["text"] == "fixture output")
        );
        let encoded = serde_json::to_string(events).unwrap();
        assert!(!encoded.contains("private chain") && !encoded.contains("private signature"));
        assert_eq!(
            events
                .iter()
                .filter(|e| e["event"]["type"] == "turn_completed")
                .count(),
            1
        );
    }
    let requests = h.requests();
    let starts: Vec<_> = requests
        .iter()
        .filter(|q| q["method"] == "StartCascade")
        .collect();
    assert_eq!(starts.len(), 2);
    assert_ne!(
        starts[0]["body"]["cascadeId"],
        starts[1]["body"]["cascadeId"]
    );
    for start in starts {
        uuid::Uuid::parse_str(start["body"]["cascadeId"].as_str().unwrap()).unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(h.root.path().join("fixture-starts"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    let quota = h
        .call("session.quota", json!({"sessionId":a,"refresh":true}))
        .await;
    assert_eq!(quota["quota"]["status"], "ready", "{quota}");
    // A conversation's allowance is its own model's, of the three the
    // account lists; changing the model changes whose it is.
    let labels = |quota: &Value| -> Vec<String> {
        quota["quota"]["windows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|window| window["label"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(labels(&quota), ["Gemini 3.6 Flash (Low)"]);
    assert_eq!(quota["quota"]["windows"][0]["remainingPercent"], 80);
    h.call(
        "session.setConfigOption",
        json!({"sessionId":a,"configId":"model","value":"Gemini 3.6 Flash (High)"}),
    )
    .await;
    let quota = h.call("session.quota", json!({"sessionId":a})).await;
    assert_eq!(labels(&quota), ["Gemini 3.6 Flash (High)"]);
    h.stop().await;
}

#[tokio::test]
async fn cancel_and_server_restart_keep_the_original_native_identity() {
    let h = Harness::new().await;
    let created = h.create().await;
    let id = &created["snapshot"]["sessionId"];
    let turn = h.start(id, "wait for cancel").await;
    h.until(id, |e| {
        e.iter().any(|e| e["event"]["type"] == "turn_started")
    })
    .await;
    h.call("turn.cancel", json!({"sessionId":id,"turnId":turn}))
        .await;
    let events = h.until(id, |e| completed(e, &turn)).await;
    assert_eq!(
        events
            .iter()
            .find(|e| e["event"]["type"] == "turn_completed")
            .unwrap()["event"]["status"],
        "cancelled"
    );
    let requests = h.requests();
    let native = requests
        .iter()
        .find(|r| r["method"] == "StartCascade")
        .unwrap()["body"]["cascadeId"]
        .clone();
    assert_eq!(
        requests
            .iter()
            .find(|r| r["method"] == "CancelCascadeInvocation")
            .unwrap()["body"]["cascadeId"],
        native
    );
    let pid = std::fs::read_to_string(h.root.path().join("fixture-starts")).unwrap();
    assert!(
        Command::new("/bin/kill")
            .args(["-KILL", "--", pid.lines().next().unwrap()])
            .status()
            .await
            .unwrap()
            .success()
    );
    h.until(id, |e| {
        e.iter().any(|e| {
            e["event"]["type"] == "notice"
                && e["event"]["text"]
                    .as_str()
                    .unwrap_or("")
                    .contains("restarted")
        })
    })
    .await;
    let next = h.start(id, "after restart").await;
    h.until(id, |e| completed(e, &next)).await;
    h.call("session.close", json!({"sessionId":id})).await;
    let opened = h.call("session.open", json!({"sessionId":id})).await;
    assert_eq!(opened["nativeResumed"], true);
    assert_eq!(opened["snapshot"]["transport"], "antigravity_server");
    let next = h.start(id, "after reopen").await;
    h.until(id, |e| completed(e, &next)).await;
    let requests = h.requests();
    assert_eq!(
        requests
            .iter()
            .filter(|q| q["method"] == "StartCascade")
            .count(),
        1
    );
    assert!(
        requests
            .iter()
            .filter(|q| q["method"] == "SendUserCascadeMessage")
            .all(|q| q["body"]["cascadeId"] == native)
    );
    assert_eq!(
        std::fs::read_to_string(h.root.path().join("fixture-starts"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    h.stop().await;
}

#[tokio::test]
async fn permissions_questions_denial_and_conversation_grants_keep_their_owner() {
    let h = Harness::new().await;
    let created = h.create_mode(Some("ask")).await;
    let id = &created["snapshot"]["sessionId"];
    for (kind, choice) in [
        ("permission", "allow_conversation"),
        ("filePermission", "deny"),
        ("runCommand", "allow_once"),
        ("mcp", "deny"),
    ] {
        let turn = h.start(id, &format!("approval {kind}")).await;
        let request = h.request().await;
        assert_eq!(request.method, "approval.request");
        assert_eq!(request.params["sessionId"], *id);
        assert_eq!(request.params["turnId"], turn);
        assert!(request.params["detail"].is_object());
        h.rpc
            .respond_success(request.id, json!({"optionId":choice}))
            .await
            .unwrap();
        let events = h.until(id, |e| completed(e, &turn)).await;
        assert_eq!(
            events
                .iter()
                .find(|e| e["turnId"] == turn && e["event"]["type"] == "turn_completed")
                .unwrap()["event"]["status"],
            "completed"
        );
    }
    h.call("session.close", json!({"sessionId":id})).await;
    h.call("session.open", json!({"sessionId":id})).await;
    let turn = h.start(id, "approval permission").await;
    h.until(id, |e| completed(e, &turn)).await;
    assert!(
        timeout(Duration::from_millis(100), h.request())
            .await
            .is_err(),
        "the exact action grant must survive reopen"
    );
    let second = h.create_mode(Some("ask")).await;
    let sid = &second["snapshot"]["sessionId"];
    let st = h.start(sid, "approval permission").await;
    let request = h.request().await;
    assert_eq!(request.params["sessionId"], *sid);
    h.rpc
        .respond_success(request.id, json!({"optionId":"deny"}))
        .await
        .unwrap();
    h.until(sid, |e| completed(e, &st)).await;
    let turn = h.start(id, "question").await;
    let request = h.request().await;
    assert_eq!(request.method, "input.request");
    assert_eq!(request.params["turnId"], turn);
    h.rpc
        .respond_success(
            request.id,
            json!({"action":"accept","values":{"q0":"b","q1":["x","y"],"q2":"custom"}}),
        )
        .await
        .unwrap();
    h.until(id, |e| completed(e, &turn)).await;
    let requests = h.requests();
    let answers: Vec<_> = requests
        .iter()
        .filter(|r| r["method"] == "HandleCascadeUserInteraction")
        .collect();
    assert!(
        answers
            .iter()
            .any(|r| r["body"]["interaction"]["filePermission"]["allow"] == false)
    );
    assert!(
        answers
            .iter()
            .filter_map(|r| r["body"]["interaction"]["permission"].as_object())
            .all(|p| p["scope"] == "PERMISSION_SCOPE_ONCE" && !p.contains_key("persistGrants"))
    );
    let question = answers
        .iter()
        .find(|r| r["body"]["interaction"].get("askQuestion").is_some())
        .unwrap();
    let rows = &question["body"]["interaction"]["askQuestion"]["responses"];
    assert_eq!(rows[0]["selectedOptionIds"], json!(["b"]));
    assert_eq!(rows[1]["selectedOptionIds"], json!(["x", "y"]));
    assert_eq!(rows[2]["writeInResponse"], "custom");
    h.stop().await;
}

#[tokio::test]
async fn stopping_refuses_native_waits_and_a_late_ui_reply_cannot_approve() {
    let h = Harness::new().await;
    let created = h.create_mode(Some("ask")).await;
    let id = &created["snapshot"]["sessionId"];
    let turn = h.start(id, "approval permission").await;
    let request = h.request().await;
    h.call("turn.cancel", json!({"sessionId":id,"turnId":turn}))
        .await;
    let _ = h
        .rpc
        .respond_success(request.id, json!({"optionId":"allow_conversation"}))
        .await;
    let events = h.until(id, |e| completed(e, &turn)).await;
    assert_eq!(
        events
            .iter()
            .find(|e| e["event"]["type"] == "turn_completed")
            .unwrap()["event"]["status"],
        "cancelled"
    );
    let requests = h.requests();
    let index = requests
        .iter()
        .position(|r| r["method"] == "HandleCascadeUserInteraction")
        .unwrap();
    let cancel = requests
        .iter()
        .position(|r| r["method"] == "CancelCascadeInvocation")
        .unwrap();
    assert!(index < cancel);
    assert_eq!(
        requests[index]["body"]["interaction"]["permission"]["allow"],
        false
    );
    assert_eq!(
        requests
            .iter()
            .filter(|r| r["method"] == "HandleCascadeUserInteraction")
            .count(),
        1
    );
    let next = h.start(id, "approval permission").await;
    let request = h.request().await;
    h.rpc
        .respond_success(request.id, json!({"optionId":"deny"}))
        .await
        .unwrap();
    h.until(id, |e| completed(e, &next)).await;
    h.stop().await;
}

#[tokio::test]
async fn policy_is_private_to_a_conversation_and_live_changes_do_not_write_shared_settings() {
    let h = Harness::new().await;
    let config = h.root.path().join(".gemini/config");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("config.json"), "{\"sentinel\":\"original\"}").unwrap();
    let a = h.create_mode(Some("ask")).await;
    let b = h.create_mode(Some("full-access")).await;
    let id = &a["snapshot"]["sessionId"];
    let updated = h
        .call(
            "session.setConfigOption",
            json!({"sessionId":id,"configId":"permission_mode","value":"always-approve"}),
        )
        .await;
    assert!(
        updated["configOptions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["id"] == "permission_mode"
                && o["currentValue"] == "always-approve"
                && o["changeBehavior"] == "live")
    );
    let requests = h.requests();
    let starts: Vec<_> = requests
        .iter()
        .filter(|r| r["method"] == "StartCascade")
        .collect();
    assert_ne!(
        starts[0]["body"]["projectEnvConfig"]["projectId"],
        starts[1]["body"]["projectEnvConfig"]["projectId"]
    );
    let changed = requests
        .iter()
        .find(|r| r["method"] == "UpdateProject")
        .unwrap();
    assert_eq!(
        changed["body"]["project"]["id"],
        starts[0]["body"]["projectEnvConfig"]["projectId"]
    );
    assert_eq!(changed["body"]["project"]["settings"]["sandboxMode"], true);
    let annotations: Vec<_> = requests
        .iter()
        .filter(|r| r["method"] == "UpdateConversationAnnotations")
        .collect();
    assert_eq!(
        annotations
            .iter()
            .map(|r| (
                r["body"]["cascadeId"].clone(),
                r["body"]["annotations"]["permissionPreset"].clone(),
                r["body"]["mergeAnnotations"].clone(),
            ))
            .collect::<Vec<_>>(),
        vec![
            (
                starts[0]["body"]["cascadeId"].clone(),
                json!("AGENT_PERMISSION_PRESET_REQUEST_REVIEW"),
                json!(true),
            ),
            (
                starts[1]["body"]["cascadeId"].clone(),
                json!("AGENT_PERMISSION_PRESET_TURBO"),
                json!(true),
            ),
            (
                starts[0]["body"]["cascadeId"].clone(),
                json!("AGENT_PERMISSION_PRESET_DEFAULT"),
                json!(true),
            ),
        ]
    );
    assert_eq!(
        b["snapshot"]["configOptions"][0]["currentValue"],
        "full-access"
    );
    h.call("session.close", json!({"sessionId":id})).await;
    let opened = h.call("session.open", json!({"sessionId":id})).await;
    assert_eq!(
        opened["snapshot"]["configOptions"][0]["currentValue"],
        "always-approve"
    );
    h.stop().await;
}

#[tokio::test]
async fn changed_interaction_on_the_same_step_requires_another_decision() {
    let h = Harness::new().await;
    let created = h.create_mode(Some("ask")).await;
    let id = &created["snapshot"]["sessionId"];
    let turn = h.start(id, "approval escalation").await;
    let first = h.request().await;
    h.rpc
        .respond_success(first.id, json!({"optionId":"allow_once"}))
        .await
        .unwrap();
    let second = h.request().await;
    assert_eq!(second.params["title"], "Approve the changed command");
    h.rpc
        .respond_success(second.id, json!({"optionId":"deny"}))
        .await
        .unwrap();
    h.until(id, |e| completed(e, &turn)).await;
    let requests = h.requests();
    let answers: Vec<_> = requests
        .iter()
        .filter(|r| r["method"] == "HandleCascadeUserInteraction")
        .collect();
    assert_eq!(answers.len(), 2);
    assert_eq!(
        answers[0]["body"]["interaction"]["stepIndex"],
        answers[1]["body"]["interaction"]["stepIndex"]
    );
    assert_eq!(
        answers[1]["body"]["interaction"]["permission"]["allow"],
        false
    );
    h.stop().await;
}

fn native_copy_fixture(h: &Harness, store: &str, native: &str) -> (PathBuf, PathBuf) {
    let directory = h.root.path().join(".gemini").join(store);
    std::fs::create_dir_all(directory.join("conversations")).unwrap();
    let catalog = rusqlite::Connection::open(directory.join("conversation_summaries.db")).unwrap();
    catalog
        .execute_batch(include_str!("fixtures/antigravity-native-history.sql"))
        .unwrap();
    catalog
        .execute(
            "DELETE FROM conversation_summaries WHERE conversation_id != 'synthetic-alpha'",
            [],
        )
        .unwrap();
    catalog
        .execute(
            "UPDATE conversation_summaries SET conversation_id=?1, workspace_uris=?2, step_count=6",
            (
                native,
                serde_json::to_string(&vec![format!("file://{}", h.root.path().display())])
                    .unwrap(),
            ),
        )
        .unwrap();
    let db = directory.join("conversations").join(format!("{native}.db"));
    let connection = rusqlite::Connection::open(&db).unwrap();
    connection
        .execute_batch(include_str!("fixtures/antigravity-native-transcript.sql"))
        .unwrap();
    connection.execute_batch("ALTER TABLE steps ADD COLUMN metadata BLOB; CREATE TABLE gen_metadata (idx INTEGER, data BLOB); CREATE TABLE parent_references (idx INTEGER, data BLOB);").unwrap();
    connection
        .execute("UPDATE trajectory_meta SET cascade_id=?1", [native])
        .unwrap();
    let artifact = directory.join("brain").join(native).join("plan.md");
    std::fs::create_dir_all(artifact.parent().unwrap()).unwrap();
    std::fs::write(&artifact, "Copy-owned plan\n").unwrap();
    let source = json!({"trajectory":{"cascadeId":native,"trajectoryId":uuid::Uuid::new_v4().to_string(),"metadata":{"projectId":"default-cli-project"},"steps":[
        {"type":"CORTEX_STEP_TYPE_USER_INPUT","status":"CORTEX_STEP_STATUS_DONE","userInput":{"userResponse":"Inspect notes.txt 🧪"}},
        {"type":"CORTEX_STEP_TYPE_PLANNER_RESPONSE","status":"CORTEX_STEP_STATUS_DONE","plannerResponse":{"thinking":"Check the file."}},
        {"type":"CORTEX_STEP_TYPE_CODE_ACTION","status":"CORTEX_STEP_STATUS_DONE","codeAction":{"isArtifactFile":true,"actionResult":{"edit":{"absoluteUri":format!("file://{}",artifact.display())}}}},
        {"type":"CORTEX_STEP_TYPE_PLANNER_RESPONSE","status":"CORTEX_STEP_STATUS_DONE","plannerResponse":{"response":"Checked notes.txt."}},
        {"type":"CORTEX_STEP_TYPE_USER_INPUT","status":"CORTEX_STEP_STATUS_DONE","userInput":{"userResponse":"Stop this turn"}},
        {"type":"CORTEX_STEP_TYPE_PLANNER_RESPONSE","status":"CORTEX_STEP_STATUS_DONE","plannerResponse":{"response":"Stopped.","stopReason":"STOP_REASON_CLIENT_CANCELED"}}
    ]},"numTotalSteps":6,"status":"CASCADE_RUN_STATUS_IDLE"});
    std::fs::write(
        h.root.path().join(format!("fixture-history-{native}.json")),
        serde_json::to_vec(&source).unwrap(),
    )
    .unwrap();
    (db, artifact)
}

#[tokio::test]
async fn failed_native_cleanup_warns_after_local_deletion_and_sign_in_is_not_required() {
    let h = Harness::new().await;
    let saved = h.create().await;
    let id = &saved["snapshot"]["sessionId"];
    std::fs::write(h.root.path().join("fixture-delete-fails"), "").unwrap();
    let result = h.call("session.delete", json!({"sessionId":id})).await;
    assert_eq!(result["deleted"], true);
    assert!(
        result["warnings"][0]
            .as_str()
            .unwrap()
            .contains("permission_denied")
    );
    assert!(!result["retained"].as_array().unwrap().is_empty());
    assert!(
        h.call("session.list", json!({})).await["sessions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        std::fs::read_dir(h.root.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e
                .file_name()
                .to_string_lossy()
                .starts_with("fixture-cascade-"))
            .count(),
        1
    );
    std::fs::remove_file(h.root.path().join("fixture-delete-fails")).unwrap();
    // No sign-in is needed to forget a saved record. Cleanup succeeds if the
    // local server can still remove its own private history while signed out.
    let saved = h.create().await;
    std::fs::write(h.root.path().join("fixture-signed-out"), "").unwrap();
    assert_eq!(
        h.call(
            "session.delete",
            json!({"sessionId":saved["snapshot"]["sessionId"]})
        )
        .await["deleted"],
        true
    );
    h.stop().await;
}

#[tokio::test]
async fn host_desktop_history_continues_in_a_mapped_workspace_as_a_private_copy() {
    let h = Harness::new().await;
    let native = uuid::Uuid::new_v4().to_string();
    let (db, _artifact) = native_copy_fixture(&h, "antigravity", &native);
    let foreign = h.root.path().join("Windows home/.gemini/antigravity");
    std::fs::create_dir_all(foreign.parent().unwrap()).unwrap();
    std::fs::rename(db.parent().unwrap().parent().unwrap(), &foreign).unwrap();
    let catalog = foreign.join("conversation_summaries.db");
    let c = rusqlite::Connection::open(&catalog).unwrap();
    c.execute(
        "UPDATE conversation_summaries SET workspace_uris='[\"file:///C:/Windows%20workspace\"]'",
        [],
    )
    .unwrap();
    drop(c);
    let original = foreign.join("conversations").join(format!("{native}.db"));
    let before = std::fs::read(&original).unwrap();
    let catalog_before = std::fs::read(&catalog).unwrap();
    h.call("agentd.initialize",json!({"nativeHistoryLocations":[{"agent":"antigravity","sourceId":"desktop","directory":foreign}]})).await;
    let identity = json!({"agent":"antigravity","transport":"native","nativeSessionId":format!("desktop:{native}")});
    let copy=h.call("nativeHistory.continue",json!({"identity":identity,"workspacePath":h.root.path(),"model":"Gemini 3.6 Flash (Low)"})).await;
    assert_eq!(copy["copiedToContinue"], true);
    assert_eq!(copy["session"]["transport"], "antigravity_server");
    assert_eq!(copy["session"]["workspacePath"], json!(h.root.path()));
    assert_eq!(copy["session"]["nativeOrigin"], identity);
    let opened = h
        .call(
            "session.open",
            json!({"sessionId":copy["session"]["sessionId"]}),
        )
        .await;
    assert_eq!(opened["snapshot"]["turns"].as_array().unwrap().len(), 2);
    assert_eq!(std::fs::read(original).unwrap(), before);
    assert_eq!(std::fs::read(catalog).unwrap(), catalog_before);
    let requests = h.requests();
    let project = requests
        .iter()
        .find(|r| r["method"] == "CreateProject")
        .unwrap()["body"]["project"]["id"]
        .as_str()
        .unwrap();
    assert_ne!(project, native);
    assert_eq!(
        std::fs::read_to_string(
            h.root
                .path()
                .join(".gemini/antigravity-synchord/brain")
                .join(project)
                .join("plan.md")
        )
        .unwrap(),
        "Copy-owned plan\n"
    );
    assert_eq!(
        std::fs::read_to_string(foreign.join("brain").join(&native).join("plan.md")).unwrap(),
        "Copy-owned plan\n"
    );
    h.stop().await;
}

#[tokio::test]
async fn saved_history_still_deletes_after_its_native_history_is_already_gone() {
    let h = Harness::new().await;
    let saved = h.create().await;
    let id = &saved["snapshot"]["sessionId"];
    let requests = h.requests();
    let native = &requests
        .iter()
        .find(|r| r["method"] == "StartCascade")
        .unwrap()["body"]["cascadeId"];
    h.call("session.close", json!({"sessionId":id})).await;
    h.call("nativeHistory.delete",json!({"identity":{"agent":"antigravity","transport":"antigravity_server","nativeSessionId":native}})).await;
    let result = h.call("session.delete", json!({"sessionId":id})).await;
    assert_eq!(result["deleted"], true);
    assert!(result["warnings"].as_array().unwrap().is_empty());
    assert!(
        h.call("session.list", json!({})).await["sessions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    h.stop().await;
}

#[tokio::test]
async fn a_native_remnant_is_reported_without_claiming_the_deleted_local_record_was_kept() {
    let h = Harness::new().await;
    let saved = h.create().await;
    let id = &saved["snapshot"]["sessionId"];
    let requests = h.requests();
    let native = requests
        .iter()
        .find(|r| r["method"] == "StartCascade")
        .unwrap()["body"]["cascadeId"]
        .as_str()
        .unwrap();
    let database = h
        .root
        .path()
        .join(".gemini/antigravity-synchord/conversations")
        .join(format!("{native}.db"));
    std::fs::create_dir_all(database.parent().unwrap()).unwrap();
    std::fs::write(&database, "native remnant").unwrap();
    std::fs::write(h.root.path().join("fixture-delete-leaves-database"), "").unwrap();
    let result = h.call("session.delete", json!({"sessionId":id})).await;
    assert_eq!(result["deleted"], true);
    let warning = result["warnings"][0].as_str().unwrap();
    assert!(warning.contains("conversation database remains"));
    assert!(!warning.contains("saved record was retained"));
    assert_eq!(std::fs::read_to_string(database).unwrap(), "native remnant");
    assert!(
        h.call("session.list", json!({})).await["sessions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    h.stop().await;
}

#[tokio::test]
async fn cli_history_continues_as_a_private_copy_with_prefix_artifacts_and_durable_boundaries() {
    let h = Harness::new().await;
    let native = uuid::Uuid::new_v4().to_string();
    let (db, artifact) = native_copy_fixture(&h, "antigravity-cli", &native);
    let before = std::fs::read(&db).unwrap();
    let identity = json!({"agent":"antigravity","transport":"native","nativeSessionId":native});
    let original = h
        .call("nativeHistory.import", json!({"identity":identity}))
        .await;
    let copy = h
        .call(
            "nativeHistory.continue",
            json!({"identity":identity,"model":"Gemini 3.6 Flash (Low)"}),
        )
        .await;
    let id = &copy["session"]["sessionId"];
    assert_ne!(id, &original["session"]["sessionId"]);
    assert_eq!(copy["session"]["transport"], "antigravity_server");
    assert_eq!(copy["session"]["nativeOrigin"], identity);
    assert_eq!(copy["alreadyImported"], false);
    assert_eq!(std::fs::read(&db).unwrap(), before);
    let again = h
        .call("nativeHistory.continue", json!({"identity":identity}))
        .await;
    assert_eq!(again["session"]["sessionId"], *id);
    assert_eq!(again["alreadyImported"], true);
    let opened = h.call("session.open", json!({"sessionId":id})).await;
    assert_eq!(opened["nativeResumed"], true);
    assert_eq!(opened["snapshot"]["turns"].as_array().unwrap().len(), 2);
    assert!(
        opened["snapshot"]["configOptions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["id"] == "permission_mode" && o["currentValue"] == "ask")
    );
    let events = h.events(id).await;
    assert!(
        events.iter().any(|e| e["event"]["type"] == "tool_call"
            && e["event"]["detail"]["content"]["text"] == "Copy-owned plan\n"),
        "{events:?}"
    );
    let first = json!("antigravity-history-turn-0");
    let fork = h
        .call("session.fork", json!({"sessionId":id,"turnId":first}))
        .await;
    h.call(
        "session.open",
        json!({"sessionId":fork["session"]["sessionId"]}),
    )
    .await;
    h.call(
        "session.rewindConversation",
        json!({"sessionId":id,"turnId":"antigravity-history-turn-4"}),
    )
    .await;
    let next = h.start(id, "copied continuation").await;
    h.until(id, |e| completed(e, &next)).await;
    let delegated = h.start(id, "delegate").await;
    let child_events = h
        .until(id, |e| {
            completed(e, &delegated)
                && e.iter().any(|event| {
                    event["event"]["type"] == "tasks_changed"
                        && event["event"]["tasks"]["items"]
                            .as_array()
                            .is_some_and(|items| items.iter().any(|t| t["status"] == "completed"))
                })
        })
        .await;
    assert!(child_events.iter().any(|e| {
        e["event"]["type"] == "tasks_changed"
            && e["event"]["tasks"]["items"]
                .as_array()
                .is_some_and(|items| items.iter().any(|t| t["kind"] == "subagent"))
    }));
    assert_eq!(std::fs::read(&db).unwrap(), before);
    assert_eq!(
        std::fs::read_to_string(&artifact).unwrap(),
        "Copy-owned plan\n"
    );
    assert!(
        !h.root
            .path()
            .join(".gemini/antigravity-synchord/conversations")
            .join(format!("{native}.db"))
            .exists()
    );
    assert!(!h.root.path().join("cli-was-launched").exists());
    let copied_native = h
        .requests()
        .iter()
        .find(|q| {
            q["method"] == "StartCascade" && q["body"].get("baseTrajectoryIdentifier").is_some()
        })
        .unwrap()["body"]["cascadeId"]
        .as_str()
        .unwrap()
        .to_owned();
    h.call("session.delete", json!({"sessionId":id})).await;
    timeout(Duration::from_secs(10), async {
        while h
            .root
            .path()
            .join(format!("fixture-project-{copied_native}.json"))
            .exists()
        {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        !h.root
            .path()
            .join(format!("fixture-cascade-{copied_native}.json"))
            .exists()
    );
    assert_eq!(std::fs::read(&db).unwrap(), before);
    assert_eq!(
        std::fs::read_to_string(&artifact).unwrap(),
        "Copy-owned plan\n"
    );
    // The separate fork's private project is still usable after its parent goes.
    let forked = &fork["session"]["sessionId"];
    let turn = h.start(forked, "fork survives deletion").await;
    h.until(forked, |e| completed(e, &turn)).await;
    h.stop().await;
}

/// A copy is refused in the middle of an answer, and one made before its
/// original grew says so and is made again on request (both measured on agy
/// 1.5.12).
#[tokio::test]
async fn cli_history_is_not_copied_mid_answer_and_a_grown_original_is_copied_again() {
    let h = Harness::new().await;
    let native = uuid::Uuid::new_v4().to_string();
    let (db, _) = native_copy_fixture(&h, "antigravity-cli", &native);
    let summary = rusqlite::Connection::open(
        db.parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("conversation_summaries.db"),
    )
    .unwrap();
    let changed = |time: &str| {
        summary
            .execute(
                "UPDATE conversation_summaries SET last_modified_time=?1",
                [time],
            )
            .unwrap()
    };
    changed("2026-11-19 10:00:00+00:00");
    let identity = json!({"agent":"antigravity","transport":"native","nativeSessionId":native});
    // A step its summary does not count yet: agy is still answering.
    summary
        .execute("UPDATE conversation_summaries SET step_count=5", [])
        .unwrap();
    let error = h
        .rpc
        .call("nativeHistory.continue", json!({"identity":identity}))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("still writing"), "{error}");
    summary
        .execute("UPDATE conversation_summaries SET step_count=6", [])
        .unwrap();
    let copy = h
        .call("nativeHistory.continue", json!({"identity":identity}))
        .await;
    assert_eq!(copy["alreadyImported"], false);
    let same = h
        .call("nativeHistory.continue", json!({"identity":identity}))
        .await;
    assert_eq!(same["session"]["sessionId"], copy["session"]["sessionId"]);
    assert!(same.get("sourceNewer").is_none(), "{same}");
    changed("2026-11-19 12:00:00+00:00");
    let stale = h
        .call("nativeHistory.continue", json!({"identity":identity}))
        .await;
    assert_eq!(stale["session"]["sessionId"], copy["session"]["sessionId"]);
    assert_eq!(stale["alreadyImported"], true);
    assert_eq!(stale["sourceNewer"], true);
    let fresh = h
        .call(
            "nativeHistory.continue",
            json!({"identity":identity,"copyAgain":true}),
        )
        .await;
    assert_eq!(fresh["alreadyImported"], false);
    assert_ne!(fresh["session"]["sessionId"], copy["session"]["sessionId"]);
    // The newest copy is the one continuing and History name from now on.
    let next = h
        .call("nativeHistory.continue", json!({"identity":identity}))
        .await;
    assert_eq!(next["session"]["sessionId"], fresh["session"]["sessionId"]);
    assert!(next.get("sourceNewer").is_none(), "{next}");
    let listed = h
        .call("nativeHistory.list", json!({"agent":"antigravity"}))
        .await;
    assert_eq!(
        listed["sessions"][0]["importedSessionId"],
        fresh["session"]["sessionId"]
    );
    h.stop().await;
}

#[tokio::test]
async fn desktop_and_cli_identities_stay_separate_and_busy_history_cannot_be_copied() {
    let h = Harness::new().await;
    let native = uuid::Uuid::new_v4().to_string();
    let (cli, _) = native_copy_fixture(&h, "antigravity-cli", &native);
    native_copy_fixture(&h, "antigravity", &native);
    native_copy_fixture(&h, "antigravity-ide", &native);
    let list = h
        .call("nativeHistory.list", json!({"agent":"antigravity"}))
        .await;
    assert_eq!(list["sessions"].as_array().unwrap().len(), 3);
    for (prefix, source_name) in [
        ("desktop", "Antigravity desktop"),
        ("ide", "Antigravity IDE"),
    ] {
        let tagged = json!({"agent":"antigravity","transport":"native","nativeSessionId":format!("{prefix}:{native}")});
        let read = h
            .call("nativeHistory.read", json!({"identity":tagged}))
            .await;
        assert_eq!(read["session"]["sourceName"], source_name);
        assert_eq!(read["session"]["identity"], tagged);
        let result = h
            .call(
                "nativeHistory.continue",
                json!({"identity":tagged,"model":"Gemini 3.6 Flash (Low)"}),
            )
            .await;
        assert_eq!(result["session"]["nativeOrigin"], tagged);
    }
    let staging_brain = h
        .root
        .path()
        .join(".gemini/antigravity-synchord/brain")
        .join(&native);
    std::fs::create_dir_all(&staging_brain).unwrap();
    let protected = staging_brain.join("older-server-artifact.md");
    std::fs::write(&protected, "Keep this existing server artifact").unwrap();
    let source_before = std::fs::read(&cli).unwrap();
    let error = h.rpc.call("nativeHistory.continue", json!({"identity":{"agent":"antigravity","transport":"native","nativeSessionId":native}})).await.unwrap_err();
    assert!(error.to_string().contains("Existing server files"));
    assert_eq!(
        std::fs::read_to_string(&protected).unwrap(),
        "Keep this existing server artifact"
    );
    assert_eq!(std::fs::read(&cli).unwrap(), source_before);
    std::fs::remove_dir_all(staging_brain).unwrap();
    let writer = rusqlite::Connection::open(
        cli.parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("conversation_summaries.db"),
    )
    .unwrap();
    writer
        .execute("UPDATE conversation_summaries SET not_fully_idle=1", [])
        .unwrap();
    assert!(h.rpc.call("nativeHistory.continue",json!({"identity":{"agent":"antigravity","transport":"native","nativeSessionId":native}})).await.is_err());
    h.stop().await;
}

#[tokio::test]
async fn server_history_has_its_own_source_and_adopts_a_private_orphan_without_copying() {
    let h = Harness::new().await;
    let native = uuid::Uuid::new_v4().to_string();
    let (db, artifact) = native_copy_fixture(&h, "antigravity-synchord", &native);
    let path = h.root.path().join(format!("fixture-history-{native}.json"));
    let mut value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    value["trajectory"]["metadata"]["projectId"] = json!(native);
    std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    let project = json!({"id":native,"name":format!("Synchord conversation {native}"),"projectResources":{"resources":[{"folderUri":format!("file://{}",h.root.path().display())}]},"projectConversations":{"conversations":[{"conversationId":native}]},"settings":{}});
    std::fs::write(
        h.root.path().join(format!("fixture-project-{native}.json")),
        serde_json::to_vec(&project).unwrap(),
    )
    .unwrap();
    let before = std::fs::read(&db).unwrap();
    let listed = h
        .call(
            "nativeHistory.list",
            json!({"agent":"antigravity","sourceId":"server"}),
        )
        .await;
    assert_eq!(listed["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(listed["sessions"][0]["sourceId"], "server");
    assert_eq!(
        listed["sessions"][0]["identity"]["transport"],
        "antigravity_server"
    );
    assert!(!h.root.path().join("fixture-starts").exists());
    let identity = listed["sessions"][0]["identity"].clone();
    let preview = h
        .call("nativeHistory.read", json!({"identity":identity}))
        .await;
    assert_eq!(preview["historyComplete"], true);
    let imported = h
        .call(
            "nativeHistory.continue",
            json!({"identity":identity,"model":"Gemini 3.6 Flash (Low)"}),
        )
        .await;
    let id = &imported["session"]["sessionId"];
    assert!(imported.get("copiedToContinue").is_none());
    assert_eq!(imported["session"]["nativeOrigin"], identity);
    assert_eq!(std::fs::read(&db).unwrap(), before);
    assert!(artifact.exists());
    assert!(!h.requests().iter().any(|r| matches!(
        r["method"].as_str(),
        Some("StartCascade" | "ForkConversation" | "DeleteCascadeTrajectory")
    )));
    let again = h
        .call("nativeHistory.import", json!({"identity":identity}))
        .await;
    assert_eq!(again["session"]["sessionId"], *id);
    assert_eq!(again["alreadyImported"], true);
    assert_eq!(
        h.call(
            "nativeHistory.list",
            json!({"agent":"antigravity","sourceId":"server"})
        )
        .await["sessions"][0]["importedSessionId"],
        *id
    );
    let saved = h.events(id).await;
    let removed = h
        .call("nativeHistory.delete", json!({"identity":identity}))
        .await;
    assert_eq!(removed["success"], true);
    assert!(!db.exists());
    assert!(!artifact.exists());
    assert_eq!(h.events(id).await, saved);
    assert!(
        h.call(
            "nativeHistory.list",
            json!({"agent":"antigravity","sourceId":"server"})
        )
        .await["sessions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let opened = h
        .call(
            "session.open",
            json!({"sessionId":id,"allowReplacement":true}),
        )
        .await;
    assert_eq!(opened["nativeResumed"], false);
    assert!(
        opened["unavailableReason"]
            .as_str()
            .unwrap()
            .contains("read-only")
    );
    assert_eq!(h.events(id).await, saved);
    h.stop().await;
}

#[tokio::test]
async fn server_history_omits_children_and_stale_summaries_and_refuses_an_open_holder() {
    let h = Harness::new().await;
    let created = h.create().await;
    let id = &created["snapshot"]["sessionId"];
    let native = h
        .requests()
        .iter()
        .find(|r| r["method"] == "StartCascade")
        .unwrap()["body"]["cascadeId"]
        .as_str()
        .unwrap()
        .to_owned();
    let (db, _) = native_copy_fixture(&h, "antigravity-synchord", &native);
    let catalog = rusqlite::Connection::open(
        db.parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("conversation_summaries.db"),
    )
    .unwrap();
    catalog.execute("INSERT INTO conversation_summaries (conversation_id,parent_conversation_id,last_modified_time,last_user_input_time,workspace_uris) VALUES ('child',?1,'','','[]'),('stale','','','','[]')",[&native]).unwrap();
    std::fs::write(db.with_file_name("child.db"), b"synthetic").unwrap();
    let listed = h
        .call(
            "nativeHistory.list",
            json!({"agent":"antigravity","sourceId":"server"}),
        )
        .await;
    assert_eq!(listed["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(listed["sessions"][0]["importedSessionId"], *id);
    let identity = listed["sessions"][0]["identity"].clone();
    assert!(
        h.rpc
            .call("nativeHistory.delete", json!({"identity":identity}))
            .await
            .is_err()
    );
    assert!(db.exists());
    drop(catalog);
    h.stop().await;
}

#[tokio::test]
async fn legacy_server_history_uses_an_explicit_private_copy_and_retries_find_that_copy() {
    let h = Harness::new().await;
    let native = uuid::Uuid::new_v4().to_string();
    let (db, _) = native_copy_fixture(&h, "antigravity-synchord", &native);
    let before = std::fs::read(&db).unwrap();
    let identity =
        json!({"agent":"antigravity","transport":"antigravity_server","nativeSessionId":native});
    let imported = h
        .call(
            "nativeHistory.continue",
            json!({"identity":identity,"model":"Gemini 3.6 Flash (Low)"}),
        )
        .await;
    assert_eq!(imported["copiedToContinue"], true);
    assert_eq!(imported["session"]["nativeOrigin"], identity);
    assert_eq!(std::fs::read(&db).unwrap(), before);
    let repeated = h
        .call("nativeHistory.continue", json!({"identity":identity}))
        .await;
    assert_eq!(repeated["copiedToContinue"], true);
    assert_eq!(
        repeated["session"]["sessionId"],
        imported["session"]["sessionId"]
    );
    assert_eq!(repeated["alreadyImported"], true);
    h.stop().await;
}

#[tokio::test]
async fn cold_server_history_deletion_refuses_a_running_child_before_any_mutation() {
    let h = Harness::new().await;
    let native = uuid::Uuid::new_v4().to_string();
    let child = uuid::Uuid::new_v4().to_string();
    let (db, artifact) = native_copy_fixture(&h, "antigravity-synchord", &native);
    let catalog = rusqlite::Connection::open(
        db.parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("conversation_summaries.db"),
    )
    .unwrap();
    catalog.execute("INSERT INTO conversation_summaries (conversation_id,parent_conversation_id,last_modified_time,last_user_input_time,workspace_uris,status,not_fully_idle) VALUES (?1,?2,'','','[]','CASCADE_RUN_STATUS_RUNNING',1)",(&child,&native)).unwrap();
    std::fs::write(
        db.with_file_name(format!("{child}.db")),
        b"owned child fixture",
    )
    .unwrap();
    std::fs::write(h.root.path().join(format!("fixture-history-{child}.json")),serde_json::to_vec(&json!({"trajectory":{"cascadeId":child,"trajectoryId":uuid::Uuid::new_v4().to_string(),"steps":[],"metadata":{"projectId":native,"parentConversationId":native}},"status":"CASCADE_RUN_STATUS_RUNNING","numTotalSteps":0})).unwrap()).unwrap();
    let identity =
        json!({"agent":"antigravity","transport":"antigravity_server","nativeSessionId":native});
    let before = std::fs::read(&db).unwrap();
    let error = h
        .rpc
        .call("nativeHistory.delete", json!({"identity":identity}))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("running"), "{error}");
    assert_eq!(std::fs::read(&db).unwrap(), before);
    assert!(artifact.exists());
    assert!(!h.requests().iter().any(|r| matches!(
        r["method"].as_str(),
        Some("DeleteProject" | "DeleteCascadeTrajectory")
    )));
    drop(catalog);
    h.stop().await;
}

#[tokio::test]
async fn server_history_delete_many_preserves_the_open_holder_and_saved_journal() {
    let h = Harness::new().await;
    let created = h.create().await;
    let held_native = h
        .requests()
        .iter()
        .find(|r| r["method"] == "StartCascade")
        .unwrap()["body"]["cascadeId"]
        .clone();
    let native = uuid::Uuid::new_v4().to_string();
    let (db, artifact) = native_copy_fixture(&h, "antigravity-synchord", &native);
    let copy_sidecar = db.with_extension("synchord-copy-usage.json");
    std::fs::write(&copy_sidecar, b"{}").unwrap();
    let identity =
        json!({"agent":"antigravity","transport":"antigravity_server","nativeSessionId":native});
    let held = json!({"agent":"antigravity","transport":"antigravity_server","nativeSessionId":held_native});
    let invalid = json!({"agent":"antigravity","transport":"antigravity_server","nativeSessionId":"../outside"});
    let imported = h
        .call("nativeHistory.import", json!({"identity":identity}))
        .await;
    let saved_id = &imported["session"]["sessionId"];
    let before = h.events(saved_id).await;
    let removed = h
        .call(
            "nativeHistory.deleteMany",
            json!({"identities":[held,invalid,identity]}),
        )
        .await;
    assert_eq!(removed["results"].as_array().unwrap().len(), 3);
    assert_eq!(removed["results"][0]["identity"], held);
    assert_eq!(removed["results"][0]["status"], "refused");
    assert!(
        removed["results"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("Close this Antigravity")
    );
    assert!(
        removed["results"][1]["reason"]
            .as_str()
            .unwrap()
            .contains("canonical conversation UUID")
    );
    assert_eq!(removed["results"][2]["identity"], identity);
    assert_eq!(removed["results"][2]["status"], "response");
    assert_eq!(removed["results"][2]["response"]["success"], true);
    assert!(!db.exists());
    assert!(!copy_sidecar.exists());
    assert!(!artifact.exists());
    assert_eq!(h.events(saved_id).await, before);
    assert!(
        h.call(
            "session.events",
            json!({"sessionId":created["snapshot"]["sessionId"],"afterSeq":0})
        )
        .await["events"]
            .is_array()
    );
    h.stop().await;
}

#[tokio::test]
async fn deletion_keeps_an_independent_legacy_root_in_the_same_private_project() {
    let h = Harness::new().await;
    let native = uuid::Uuid::new_v4().to_string();
    let sibling = uuid::Uuid::new_v4().to_string();
    let (db, artifact) = native_copy_fixture(&h, "antigravity-synchord", &native);
    let path = h.root.path().join(format!("fixture-history-{native}.json"));
    let mut value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    value["trajectory"]["metadata"]["projectId"] = json!(native);
    std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    std::fs::write(h.root.path().join(format!("fixture-project-{native}.json")),serde_json::to_vec(&json!({"id":native,"name":format!("Synchord conversation {native}"),"projectConversations":{"conversations":[{"conversationId":native},{"conversationId":sibling}]}})).unwrap()).unwrap();
    let sibling_db = db.with_file_name(format!("{sibling}.db"));
    std::fs::write(&sibling_db, b"independent legacy root").unwrap();
    let catalog = rusqlite::Connection::open(
        db.parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("conversation_summaries.db"),
    )
    .unwrap();
    catalog.execute("INSERT INTO conversation_summaries (conversation_id,project_id,last_modified_time,last_user_input_time,workspace_uris) VALUES (?1,?2,'','','[]')",(&sibling,&native)).unwrap();
    let identity =
        json!({"agent":"antigravity","transport":"antigravity_server","nativeSessionId":native});
    let removed = h
        .call("nativeHistory.delete", json!({"identity":identity}))
        .await;
    assert_eq!(removed["success"], true);
    assert!(!db.exists());
    assert!(!artifact.exists());
    assert_eq!(
        std::fs::read(sibling_db).unwrap(),
        b"independent legacy root"
    );
    assert!(!h.requests().iter().any(|r| r["method"] == "DeleteProject"));
    assert!(
        h.root
            .path()
            .join(format!("fixture-project-{native}.json"))
            .exists()
    );
    drop(catalog);
    h.stop().await;
}

#[tokio::test]
async fn project_folders_keep_exact_private_ownership_across_resume_fork_and_policy_changes() {
    let h = Harness::new().await;
    let primary = h.root.path().join("primary");
    let extra = h.root.path().join("extra");
    std::fs::create_dir(&primary).unwrap();
    std::fs::create_dir(&extra).unwrap();
    let project = h
        .call(
            "project.add",
            json!({"workspacePath":primary,"name":"Two folders","folders":[primary,extra]}),
        )
        .await;
    let created = h
        .call(
            "session.create",
            json!({"agent":"antigravity","transport":"antigravity_server","workspacePath":primary,"model":"Gemini 3.6 Flash (Low)"}),
        )
        .await;
    let id = &created["snapshot"]["sessionId"];
    let resources = h
        .requests()
        .into_iter()
        .find(|q| q["method"] == "CreateProject")
        .unwrap()["body"]["project"]["projectResources"]["resources"]
        .clone();
    assert_eq!(resources.as_array().unwrap().len(), 2);
    h.call(
        "project.update",
        json!({"workspaceRoot":project["project"]["workspaceRoot"],"folders":[primary]}),
    )
    .await;
    h.call("session.close", json!({"sessionId":id})).await;
    h.call("session.open", json!({"sessionId":id})).await;
    h.call(
        "session.setConfigOption",
        json!({"sessionId":id,"configId":"permission_mode","value":"ask"}),
    )
    .await;
    let updated = h
        .requests()
        .into_iter()
        .rev()
        .find(|q| q["method"] == "UpdateProject")
        .unwrap();
    assert_eq!(
        updated["body"]["project"]["projectResources"]["resources"],
        resources
    );
    let turn = h.start(id, "first boundary").await;
    h.until(id, |events| completed(events, &turn)).await;
    let fork = h.call("session.fork", json!({"sessionId":id})).await;
    let child = h
        .requests()
        .into_iter()
        .rev()
        .find(|q| q["method"] == "CreateProject")
        .unwrap();
    assert_eq!(
        child["body"]["project"]["projectResources"]["resources"],
        resources
    );
    h.call(
        "session.open",
        json!({"sessionId":fork["session"]["sessionId"]}),
    )
    .await;
    h.stop().await;
}

/// Antigravity names a conversation at its first step. A first turn that runs
/// on does not keep the conversation on its first words until it ends (the
/// lane's conversation of 2026-10-16 did: its name was read only at a turn's
/// end).
#[tokio::test]
async fn a_conversation_takes_antigravitys_name_while_its_first_turn_runs() {
    let h = Harness::new().await;
    std::fs::write(
        h.root.path().join("fixture-title"),
        "Login Rate Limiting Plan\n",
    )
    .unwrap();
    let created = h.create().await;
    let id = &created["snapshot"]["sessionId"];
    // The stand-in keeps this turn at work until it is stopped.
    let turn = h.start(id, "wait for cancel").await;
    let row = timeout(Duration::from_secs(20), async {
        loop {
            let state = h.call("state.snapshot", json!({})).await;
            let row = state["sessions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| &row["sessionId"] == id)
                .cloned()
                .unwrap();
            if row["title"] == "Login Rate Limiting Plan" {
                return row;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    })
    .await
    .expect("Antigravity's name while its first turn runs");
    assert_eq!(row["titleSource"], "agent");
    assert!(
        !completed(&h.events(id).await, &turn),
        "the turn is still at work"
    );
    h.call("turn.cancel", json!({"sessionId":id,"turnId":turn}))
        .await;
    h.until(id, |e| completed(e, &turn)).await;
    h.stop().await;
}

#[tokio::test]
async fn context_status_usage_and_skills_answer_locally_without_model_turns_and_keep_fork_and_rewind_sound()
 {
    let h = Harness::new().await;
    std::fs::write(h.root.path().join("fixture-auth"), "").unwrap();
    std::fs::write(h.root.path().join("fixture-email"), "").unwrap();
    std::fs::write(h.root.path().join("fixture-quota-summary"), "recorded").unwrap();
    std::fs::write(h.root.path().join("fixture-model-apart"), "").unwrap();

    let health = h
        .call("agent.health", json!({"agents":["antigravity"]}))
        .await;
    assert_eq!(
        health["agents"][0]["account"]["email"],
        "private-person@example.com"
    );

    let created = h.create().await;
    let id = &created["snapshot"]["sessionId"];

    for bad in [
        "/context extra",
        "/status now",
        "/usage weekly",
        "/skills all",
    ] {
        let error = h
            .rpc
            .call("turn.start", json!({"sessionId":id,"prompt":bad}))
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("takes no argument"),
            "{bad}: {error}"
        );
    }

    let first = h.start(id, "first prompt").await;
    h.until(id, |e| completed(e, &first)).await;
    let sends_after_first = h
        .requests()
        .into_iter()
        .filter(|r| r["method"] == "SendUserCascadeMessage")
        .count();
    assert_eq!(sends_after_first, 1);

    let context_turn = h.start(id, "/context").await;
    let events = h.until(id, |e| completed(e, &context_turn)).await;
    let (context_out, context_reason) = read_command_output(&events, &context_turn);
    assert_eq!(context_reason, "client_command");
    assert!(
        context_out.contains("### Antigravity context"),
        "{context_out}"
    );
    assert!(
        context_out.contains("20,254 / 256,000 tokens"),
        "{context_out}"
    );
    assert!(context_out.contains("System prompt"), "{context_out}");
    assert!(context_out.contains("14,144"), "{context_out}");

    let status_turn = h.start(id, "/status").await;
    let events = h.until(id, |e| completed(e, &status_turn)).await;
    let (status_out, status_reason) = read_command_output(&events, &status_turn);
    assert_eq!(status_reason, "client_command");
    assert!(
        status_out.contains("### Antigravity status and allowances"),
        "{status_out}"
    );
    assert!(
        status_out.contains("| Account | Google account · Google AI Pro |"),
        "{status_out}"
    );
    assert!(
        status_out.contains("5 hours · Gemini Models"),
        "{status_out}"
    );
    assert!(
        status_out.contains("7 days · Gemini Models"),
        "{status_out}"
    );
    assert!(status_out.contains("Gemini 4 Argon"), "{status_out}");
    assert!(
        status_out
            .contains("| Unavailable measurement | not reported | not reported | not reported |"),
        "{status_out}"
    );
    assert!(!status_out.contains("private-person@example.com"));
    assert!(!status_out.contains('@'));

    let usage_turn = h.start(id, "/usage").await;
    let events = h.until(id, |e| completed(e, &usage_turn)).await;
    let (usage_out, usage_reason) = read_command_output(&events, &usage_turn);
    assert_eq!(usage_reason, "client_command");
    assert_eq!(usage_out, status_out);

    let skills_turn = h.start(id, "/skills").await;
    let events = h.until(id, |e| completed(e, &skills_turn)).await;
    let (skills_out, skills_reason) = read_command_output(&events, &skills_turn);
    assert_eq!(skills_reason, "client_command");
    assert!(
        skills_out.contains("### Antigravity commands and skills"),
        "{skills_out}"
    );
    assert!(
        skills_out.contains("`/status` (alias: `/usage`)"),
        "{skills_out}"
    );
    assert!(skills_out.contains("`/plan` — Plan first"), "{skills_out}");
    assert!(skills_out.contains("`/compact`"), "{skills_out}");
    assert!(
        skills_out.contains("`/fixture-skill` — Fixture skill"),
        "{skills_out}"
    );
    assert!(!skills_out.contains("PRIVATE_PLAN_EXPANSION"));
    assert!(!skills_out.contains("PRIVATE_SKILL_EXPANSION"));
    assert!(!skills_out.contains("skill.md"));

    // None of /context, /status, /usage, or /skills sent a model message.
    let sends_after_commands = h
        .requests()
        .into_iter()
        .filter(|r| r["method"] == "SendUserCascadeMessage")
        .count();
    assert_eq!(sends_after_commands, sends_after_first);

    // Forking with trailing client_command turns succeeds at the latest native boundary.
    let forked = h.call("session.fork", json!({"sessionId":id})).await;
    assert!(forked["session"]["sessionId"].is_string(), "{forked}");

    // Rewinding before a trailing client_command turn skips RevertToCascadeStep.
    let reverts_before = h
        .requests()
        .into_iter()
        .filter(|r| r["method"] == "RevertToCascadeStep")
        .count();
    let rewound_local = h
        .call(
            "session.rewindConversation",
            json!({"sessionId":id,"turnId":skills_turn}),
        )
        .await;
    assert_eq!(rewound_local["prefill"], "/skills");
    let reverts_after_local = h
        .requests()
        .into_iter()
        .filter(|r| r["method"] == "RevertToCascadeStep")
        .count();
    assert_eq!(reverts_after_local, reverts_before);

    // Rewinding before an earlier client_command turn followed by a native turn
    // reverts native history cleanly to before that later native turn.
    let second = h.start(id, "second prompt").await;
    h.until(id, |e| completed(e, &second)).await;
    let rewound_across_native = h
        .call(
            "session.rewindConversation",
            json!({"sessionId":id,"turnId":context_turn}),
        )
        .await;
    assert_eq!(rewound_across_native["prefill"], "/context");
    let reverts_after_native = h
        .requests()
        .into_iter()
        .filter(|r| r["method"] == "RevertToCascadeStep")
        .count();
    assert_eq!(reverts_after_native, reverts_before + 1);

    h.stop().await;
}

fn read_command_output(events: &[Value], turn: &Value) -> (String, String) {
    let text = events
        .iter()
        .filter(|e| e["turnId"] == *turn && e["event"]["type"] == "command_output")
        .filter_map(|e| e["event"]["text"].as_str())
        .collect::<Vec<_>>()
        .join("");
    let reason = events
        .iter()
        .find(|e| e["turnId"] == *turn && e["event"]["type"] == "turn_completed")
        .and_then(|e| e["event"]["stop_reason"].as_str())
        .unwrap_or("")
        .to_owned();
    (text, reason)
}

#[tokio::test]
async fn auto_permission_mode_presets_switching_approvals_and_usage_notes() {
    let h = Harness::new().await;
    let created = h.create_mode(Some("auto")).await;
    let id = &created["snapshot"]["sessionId"];

    let create_req = h
        .requests()
        .into_iter()
        .find(|r| r["method"] == "CreateProject")
        .unwrap();
    assert_eq!(
        create_req["body"]["project"]["settings"],
        json!({
            "sandboxMode": true,
            "autoExecutionPolicy": "CASCADE_COMMANDS_AUTO_EXECUTION_AUTO",
            "fileAccessPolicy": "AGENT_SETTING_POLICY_ASK",
            "permissionPreset": "AGENT_PERMISSION_PRESET_AUTO"
        })
    );
    let ann_req = h
        .requests()
        .into_iter()
        .find(|r| r["method"] == "UpdateConversationAnnotations")
        .unwrap();
    assert_eq!(
        ann_req["body"]["annotations"]["permissionPreset"],
        "AGENT_PERMISSION_PRESET_AUTO"
    );

    // `/usage` and `session.context` explain Auto safety-model calls without
    // changing recorded token numbers.
    let usage_turn = h.start(id, "/usage").await;
    let usage_events = h.until(id, |e| completed(e, &usage_turn)).await;
    let (usage_text, usage_reason) = read_command_output(&usage_events, &usage_turn);
    assert_eq!(usage_reason, "client_command");
    assert!(
        usage_text.contains("| Permissions | Auto |"),
        "{usage_text}"
    );
    assert!(usage_text.contains("PolicyGuardian"), "{usage_text}");

    let safety_turn = h.start(id, "auto safety check").await;
    h.until(id, |e| completed(e, &safety_turn)).await;
    let ctx = h
        .call("session.context", json!({"sessionId": id, "refresh": true}))
        .await;
    let notes = ctx["notes"].as_array().unwrap();
    assert!(
        notes.iter().any(|n| {
            n.as_str().is_some_and(|s| {
                s.contains("1 Auto safety-model check") && s.contains("PolicyGuardian")
            })
        }),
        "{ctx}"
    );
    assert_eq!(ctx["totalUsage"]["input"], 14144);
    assert_eq!(ctx["totalUsage"]["output"], 12);

    // Live switch Auto -> Ask -> Auto -> Automatic in sandbox updates server
    // preset, and Auto never auto-answers native permission requests.
    for (target, expected_preset) in [
        ("ask", "AGENT_PERMISSION_PRESET_REQUEST_REVIEW"),
        ("auto", "AGENT_PERMISSION_PRESET_AUTO"),
        ("always-approve", "AGENT_PERMISSION_PRESET_DEFAULT"),
        ("auto", "AGENT_PERMISSION_PRESET_AUTO"),
    ] {
        let switched = h
            .call(
                "session.setConfigOption",
                json!({"sessionId": id, "configId": "permission_mode", "value": target}),
            )
            .await;
        let opts = switched["configOptions"].as_array().unwrap();
        assert!(
            opts.iter()
                .any(|o| o["id"] == "permission_mode" && o["currentValue"] == target),
            "{switched}"
        );
        let latest_ann = h
            .requests()
            .into_iter()
            .rev()
            .find(|r| r["method"] == "UpdateConversationAnnotations")
            .unwrap();
        assert_eq!(
            latest_ann["body"]["annotations"]["permissionPreset"],
            expected_preset
        );
    }

    let approval_turn = h.start(id, "approval permission").await;
    let approval_req = h.request().await;
    assert_eq!(approval_req.method, "approval.request");
    h.rpc
        .respond_success(approval_req.id, json!({"optionId": "deny"}))
        .await
        .unwrap();
    h.until(id, |e| completed(e, &approval_turn)).await;

    h.stop().await;

    // When a host reports `sandboxAvailable: false`, Auto's choice description
    // states honestly that it falls back to asking before commands run.
    let no_sandbox = Harness::new().await;
    std::fs::write(no_sandbox.root.path().join("fixture-no-sandbox"), "").unwrap();
    let ns_created = no_sandbox.create_mode(Some("ask")).await;
    let ns_mode = ns_created["snapshot"]["configOptions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == "permission_mode")
        .unwrap();
    let ns_auto = ns_mode["choices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["value"] == "auto")
        .unwrap();
    assert!(
        ns_auto["description"]
            .as_str()
            .unwrap()
            .contains("falls back to asking"),
        "{ns_auto}"
    );
    let agents = no_sandbox.call("agent.list", json!({})).await["agents"]
        .as_array()
        .unwrap()
        .clone();
    let ag = agents.iter().find(|a| a["id"] == "antigravity").unwrap();
    let auto_mode = ag["permissionModes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["value"] == "auto")
        .unwrap();
    assert!(
        auto_mode["description"]
            .as_str()
            .unwrap()
            .contains("falls back to asking"),
        "{auto_mode}"
    );
    no_sandbox.stop().await;
}

#[tokio::test]
async fn memory_read_reports_unsupported_for_antigravity_without_server_calls() {
    let h = Harness::new().await;
    let created = h.create().await;
    let id = &created["snapshot"]["sessionId"];

    let before = h.requests().len();
    let response = h
        .call("session.memory.read", json!({"sessionId": id}))
        .await;
    assert_eq!(response["memory"]["status"], "unsupported", "{response}");
    let reason = response["memory"]["reason"].as_str().unwrap();
    assert!(
        reason.contains("deprecated") && reason.contains("Knowledge Items"),
        "{reason}"
    );
    assert_eq!(h.requests().len(), before);

    h.call("session.close", json!({"sessionId": id})).await;
    let closed = h
        .rpc
        .call("session.memory.read", json!({"sessionId": id}))
        .await;
    assert!(closed.is_err(), "{closed:?}");

    h.call("session.open", json!({"sessionId": id})).await;
    let reopened = h
        .call("session.memory.read", json!({"sessionId": id}))
        .await;
    assert_eq!(reopened["memory"]["status"], "unsupported", "{reopened}");

    h.stop().await;
}
