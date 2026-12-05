//! Native Claude start choices over production dispatch, with an owned CLI
//! stand-in. No account, settings file or model is used.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, path::Path, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};
struct Harness {
    root: tempfile::TempDir,
    child: Child,
    rpc: RpcClient,
}
impl Harness {
    async fn new(legacy: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("claude");
        std::fs::write(&path, include_str!("fixtures/claude-start-options.py")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (child, rpc) = Self::launch(root.path(), legacy).await;
        Self { root, child, rpc }
    }
    async fn launch(root: &Path, legacy: bool) -> (Child, RpcClient) {
        let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
        command
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root)
            .env("SYNCHORD_STATE_DIR", root.join("state"))
            .env("SYNCHORD_CLAUDE_PATH", root.join("claude"))
            .env("SYNCHORD_CODEX_PATH", root.join("must-not-start"));
        if legacy {
            command.env("NO_CHOICES", "1");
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
        (child, rpc)
    }
    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        timeout(Duration::from_secs(12), self.rpc.call(method, params))
            .await
            .unwrap()
            .map_err(|e| e.to_string())
    }
    async fn create(&self, choices: Value) -> Value {
        let created = self.call("session.create",json!({"workspacePath":self.root.path(),"agent":"claude","transport":"native","startChoices":choices,"reasoningEffort":"low"})).await.unwrap();
        assert_eq!(created["snapshot"]["acceptsImagePrompts"], true);
        assert_eq!(created["snapshot"]["imageInputSupported"], true);
        created
    }
    async fn set(&self, id: &Value, key: &str, value: &str) -> Result<Value, String> {
        self.call(
            "session.setConfigOption",
            json!({"sessionId":id,"configId":key,"value":value}),
        )
        .await
    }
    fn log(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("native-calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }
    async fn stop(&mut self) {
        self.call("agentd.shutdown", json!({})).await.unwrap();
        timeout(Duration::from_secs(10), self.child.wait())
            .await
            .unwrap()
            .unwrap();
    }
    async fn turn(&self, id: &Value) -> String {
        self.turn_saying(id, "reply briefly").await
    }
    async fn turn_saying(&self, id: &Value, prompt: &str) -> String {
        let turn = self
            .call("turn.start", json!({"sessionId":id,"prompt":prompt}))
            .await
            .unwrap()["turnId"]
            .clone();
        timeout(Duration::from_secs(10), async {
            loop {
                let e = self
                    .call("session.events", json!({"sessionId":id,"afterSeq":0}))
                    .await
                    .unwrap();
                let rows = e["events"].as_array().unwrap();
                if rows
                    .iter()
                    .any(|r| r["turnId"] == turn && r["event"]["type"] == "turn_completed")
                {
                    return rows
                        .iter()
                        .filter(|r| {
                            r["turnId"] == turn && r["event"]["type"] == "agent_message_chunk"
                        })
                        .map(|r| r["event"]["text"].as_str().unwrap())
                        .collect();
                }
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap()
    }
}
fn option<'a>(rows: &'a Value, key: &str) -> &'a Value {
    rows.as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == key)
        .unwrap()
}

#[tokio::test]
async fn tool_restrictions_are_native_launch_args_and_survive_reopening() {
    let mut h = Harness::new(false).await;
    let created = h.call("session.create", json!({
        "workspacePath":h.root.path(), "agent":"claude", "transport":"native", "reasoningEffort":"low",
        "toolRestrictions":{"allowTools":["Read","Grep"], "disallowTools":["mcp__*","Edit"]},
    })).await.unwrap();
    let id = &created["snapshot"]["sessionId"];
    h.call("session.close", json!({"sessionId":id}))
        .await
        .unwrap();
    h.call("session.open", json!({"sessionId":id}))
        .await
        .unwrap();
    let args = h
        .log()
        .into_iter()
        .filter(|row| row["kind"] == "launch")
        .collect::<Vec<_>>();
    assert_eq!(args.len(), 2);
    for launch in args {
        let argv = launch["argv"].as_array().unwrap();
        assert!(
            argv.windows(2)
                .any(|pair| pair == [json!("--tools"), json!("Read,Grep")])
        );
        assert!(
            argv.windows(2)
                .any(|pair| pair == [json!("--disallowedTools"), json!("mcp__*,Edit")])
        );
    }
    h.stop().await;
}

#[tokio::test]
async fn native_workspace_choices_have_start_and_live_semantics_and_do_not_create_sessions() {
    let mut h = Harness::new(false).await;
    let options = h
        .call(
            "agent.startOptions",
            json!({"agent":"claude","transport":"native","workspacePath":h.root.path()}),
        )
        .await
        .unwrap();
    assert_eq!(
        option(&options["options"], "agent_variant")["changeBehavior"],
        "new_session"
    );
    assert_eq!(
        option(&options["options"], "output_style")["changeBehavior"],
        "live"
    );
    assert!(
        option(&options["options"], "agent_variant")["choices"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["value"] == "owned")
    );
    let other = h.root.path().join("other");
    std::fs::create_dir(&other).unwrap();
    let second = h
        .call(
            "agent.startOptions",
            json!({"agent":"claude","transport":"native","workspacePath":other}),
        )
        .await
        .unwrap();
    assert_ne!(
        option(&options["options"], "agent_variant")["choices"],
        option(&second["options"], "agent_variant")["choices"]
    );
    assert_eq!(
        h.call(
            "agent.startOptions",
            json!({"agent":"codex","transport":"native","workspacePath":h.root.path()})
        )
        .await
        .unwrap()["options"],
        json!([])
    );
    let stored = h.call("state.snapshot", json!({})).await.unwrap();
    assert!(stored["sessions"].as_array().unwrap().is_empty());
    std::fs::remove_file(h.root.path().join("claude")).unwrap();
    assert!(
        h.call(
            "agent.startOptions",
            json!({"agent":"claude","transport":"native","workspacePath":h.root.path()})
        )
        .await
        .unwrap_err()
        .contains("Cannot inspect")
    );
    h.stop().await;
}

#[tokio::test]
async fn selected_agent_model_and_style_apply_and_every_live_edit_keeps_them() {
    let mut h = Harness::new(false).await;
    let created = h
        .create(json!({"agentVariant":"owned","outputStyle":"Concise"}))
        .await;
    let id = created["snapshot"]["sessionId"].clone();
    let options = &created["snapshot"]["configOptions"];
    assert_eq!(option(options, "agent_variant")["currentValue"], "owned");
    assert_eq!(option(options, "output_style")["currentValue"], "Concise");
    assert_eq!(option(options, "model")["currentValue"], "haiku");
    assert_eq!(h.turn(&id).await, "AGENT=owned STYLE=Concise");
    h.set(&id, "reasoning_effort", "high").await.unwrap();
    let changed = h.set(&id, "output_style", "owned").await.unwrap();
    assert_eq!(
        option(&changed["configOptions"], "output_style")["currentValue"],
        "Owned"
    );
    let extra_directory = tempfile::tempdir().unwrap();
    let extra = extra_directory.path();
    h.call(
        "session.directories.change",
        json!({"sessionId":id,"directory":extra}),
    )
    .await
    .unwrap();
    h.set(&id, "model", "default").await.unwrap();
    let modeled = h.set(&id, "model", "haiku").await.unwrap();
    assert_eq!(
        option(&modeled["configOptions"], "output_style")["currentValue"],
        "Owned"
    );
    h.set(&id, "fast_mode", "on").await.unwrap();
    h.set(&id, "permission_mode", "plan").await.unwrap();
    assert_eq!(h.turn(&id).await, "AGENT=owned STYLE=Owned");
    assert!(
        h.set(&id, "agent_variant", "owned")
            .await
            .unwrap_err()
            .contains("new conversation")
    );
    assert!(h.set(&id, "output_style", "not-listed").await.is_err());
    assert!(
        h.set(&id, "output_style", "Refused")
            .await
            .unwrap_err()
            .contains("fixture: style refused")
    );
    let reset = h.set(&id, "output_style", "default").await.unwrap();
    assert_eq!(
        option(&reset["configOptions"], "agent_variant")["currentValue"],
        "owned"
    );
    let frames = h.log();
    let settings: Vec<_> = frames
        .iter()
        .filter_map(|r| {
            let q = &r["frame"];
            (q["request"]["subtype"] == "apply_flag_settings").then_some(&q["request"]["settings"])
        })
        .filter(|s| s["outputStyle"] != "Refused")
        .collect();
    assert!(settings.iter().any(|s| s["outputStyle"] == "Owned"
        && s["effortLevel"] == "high"
        && s["fastMode"] == true
        && s["permissions"]["additionalDirectories"] == json!([extra])));
    h.stop().await;
}

#[tokio::test]
async fn the_same_native_identity_and_saved_choices_survive_process_restart() {
    let mut h = Harness::new(false).await;
    let created = h
        .create(json!({"agentVariant":"owned","outputStyle":"Concise"}))
        .await;
    let id = created["snapshot"]["sessionId"].clone();
    h.set(&id, "output_style", "Owned").await.unwrap();
    assert_eq!(h.turn(&id).await, "AGENT=owned STYLE=Owned");
    let first = h
        .log()
        .into_iter()
        .find(|r| {
            r["kind"] == "launch"
                && r["argv"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|v| v == "--session-id")
        })
        .unwrap();
    let args = first["argv"].as_array().unwrap();
    let native = args[args.iter().position(|a| a == "--session-id").unwrap() + 1].clone();
    h.stop().await;
    let (child, rpc) = Harness::launch(h.root.path(), false).await;
    h.child = child;
    h.rpc = rpc;
    let opened = h
        .call("session.open", json!({"sessionId":id}))
        .await
        .unwrap();
    assert_eq!(opened["snapshot"]["sessionId"], id);
    assert_eq!(
        option(&opened["snapshot"]["configOptions"], "agent_variant")["currentValue"],
        "owned"
    );
    assert_eq!(
        option(&opened["snapshot"]["configOptions"], "output_style")["currentValue"],
        "Owned"
    );
    assert_eq!(h.turn(&id).await, "AGENT=owned STYLE=Owned");
    assert!(h.log().iter().any(|r| {
        r["kind"] == "launch"
            && r["argv"]
                .as_array()
                .unwrap()
                .windows(2)
                .any(|a| a[0] == "--resume" && a[1] == native)
    }));
    h.stop().await;
}

#[tokio::test]
async fn a_plugin_directory_loads_at_start_and_again_on_reopen() {
    let mut h = Harness::new(false).await;
    let plugins = h.root.path().join("plugins");
    std::fs::create_dir_all(&plugins).unwrap();
    let path = plugins.to_str().unwrap().to_owned();
    let loaded = |log: &[Value]| {
        log.iter()
            .filter(|r| {
                r["kind"] == "launch"
                    && r["argv"]
                        .as_array()
                        .unwrap()
                        .windows(2)
                        .any(|a| a[0] == "--plugin-dir" && a[1] == path.as_str())
            })
            .count()
    };
    let created = h
        .call(
            "session.create",
            json!({"workspacePath":h.root.path(),"agent":"claude","transport":"native","reasoningEffort":"low","pluginDir":plugins}),
        )
        .await
        .unwrap();
    let id = created["snapshot"]["sessionId"].clone();
    let chosen = option(&created["snapshot"]["configOptions"], "plugin_dir");
    assert_eq!(chosen["currentValue"], path.as_str());
    assert_eq!(chosen["changeBehavior"], "new_session");
    assert_eq!(h.turn(&id).await, "AGENT= STYLE=default");
    assert_eq!(loaded(&h.log()), 1);
    h.stop().await;
    let (child, rpc) = Harness::launch(h.root.path(), false).await;
    h.child = child;
    h.rpc = rpc;
    let opened = h
        .call("session.open", json!({"sessionId":id}))
        .await
        .unwrap();
    assert_eq!(
        option(&opened["snapshot"]["configOptions"], "plugin_dir")["currentValue"],
        path.as_str()
    );
    assert_eq!(h.turn(&id).await, "AGENT= STYLE=default");
    assert_eq!(loaded(&h.log()), 2);
    // Without one, none is passed and none is listed.
    let plain = h.create(json!({})).await;
    assert!(
        !plain["snapshot"]["configOptions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["id"] == "plugin_dir")
    );
    assert_eq!(loaded(&h.log()), 2);
    h.stop().await;
}

#[tokio::test]
async fn an_advisor_and_a_compact_window_hold_for_this_conversation_and_its_reopening() {
    let mut h = Harness::new(false).await;
    let created = h.create(json!({})).await;
    let id = created["snapshot"]["sessionId"].clone();
    let values = |option: &Value| {
        option["choices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|choice| choice["value"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let advisor = option(&created["snapshot"]["configOptions"], "advisor");
    assert_eq!(advisor["currentValue"], "off");
    assert_eq!(values(advisor), ["off", "opus", "sonnet"]);
    let window = option(&created["snapshot"]["configOptions"], "auto_compact_window");
    assert_eq!(window["currentValue"], "default");
    // The fixture's model is Opus at 200K: no window past it.
    assert_eq!(values(window), ["default", "100000", "200000"]);
    let set = h.set(&id, "advisor", "opus").await.unwrap();
    assert_eq!(
        option(&set["configOptions"], "advisor")["currentValue"],
        "opus"
    );
    // Claude Code leaves an advisor weaker than the conversation's model without
    // effect: refused with why, and Opus kept.
    let refused = h.set(&id, "advisor", "sonnet").await.unwrap_err();
    assert!(refused.contains("not in effect"), "{refused}");
    let set = h.set(&id, "auto_compact_window", "100000").await.unwrap();
    assert_eq!(
        option(&set["configOptions"], "advisor")["currentValue"],
        "opus"
    );
    assert_eq!(
        option(&set["configOptions"], "auto_compact_window")["currentValue"],
        "100000"
    );
    assert!(h.set(&id, "auto_compact_window", "400000").await.is_err());
    // Applied through the flag layer, never a settings file.
    let applied = h
        .log()
        .into_iter()
        .rev()
        .find(|r| r["kind"] == "frame" && r["frame"]["request"]["subtype"] == "apply_flag_settings")
        .unwrap();
    assert_eq!(
        applied["frame"]["request"]["settings"]["advisorModel"],
        "opus"
    );
    assert_eq!(
        applied["frame"]["request"]["settings"]["autoCompactWindow"],
        100000
    );
    assert!(!h.root.path().join(".claude/settings.json").exists());
    // A reopen starts with both.
    h.stop().await;
    let (child, rpc) = Harness::launch(h.root.path(), false).await;
    h.child = child;
    h.rpc = rpc;
    let opened = h
        .call("session.open", json!({"sessionId":id}))
        .await
        .unwrap();
    assert_eq!(
        option(&opened["snapshot"]["configOptions"], "advisor")["currentValue"],
        "opus"
    );
    assert_eq!(
        option(&opened["snapshot"]["configOptions"], "auto_compact_window")["currentValue"],
        "100000"
    );
    let relaunch = h
        .log()
        .into_iter()
        .rev()
        .find(|r| r["kind"] == "launch")
        .unwrap();
    let args = relaunch["argv"].as_array().unwrap();
    let flags: Value = serde_json::from_str(
        args[args.iter().position(|a| a == "--settings").unwrap() + 1]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(flags["advisorModel"], "opus");
    assert_eq!(flags["autoCompactWindow"], 100000);
    // Off takes it away again.
    let off = h.set(&id, "advisor", "off").await.unwrap();
    assert_eq!(
        option(&off["configOptions"], "advisor")["currentValue"],
        "off"
    );
    h.stop().await;
}

#[tokio::test]
async fn a_fallback_model_starts_claude_code_again_and_its_switch_is_recorded() {
    let mut h = Harness::new(false).await;
    let created = h.create(json!({})).await;
    let id = created["snapshot"]["sessionId"].clone();
    let launches = |h: &Harness| {
        h.log()
            .into_iter()
            .filter(|r| r["kind"] == "launch")
            .collect::<Vec<_>>()
    };
    let flags_of = |launch: &Value| -> Value {
        let args = launch["argv"].as_array().unwrap();
        args.iter()
            .position(|a| a == "--settings")
            .map_or(json!({}), |at| {
                serde_json::from_str(args[at + 1].as_str().unwrap()).unwrap()
            })
    };
    let fallback = option(&created["snapshot"]["configOptions"], "fallback_model");
    assert_eq!(fallback["currentValue"], "default");
    // The model menu's other models: never the conversation's own.
    let values: Vec<_> = fallback["choices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|choice| choice["value"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(values, ["default", "haiku"]);
    assert!(h.set(&id, "fallback_model", "opus").await.is_err());
    let set = h.set(&id, "fallback_model", "haiku").await.unwrap();
    assert_eq!(
        option(&set["configOptions"], "fallback_model")["currentValue"],
        "haiku"
    );
    // Claude Code reads it at start: the next message starts it again, with it.
    assert_eq!(launches(&h).len(), 1);
    h.turn(&id).await;
    let started = launches(&h);
    assert_eq!(started.len(), 2);
    assert_eq!(flags_of(&started[1])["fallbackModel"], json!(["haiku"]));
    // Before its first message there is no transcript to resume: the same id again.
    let native = |launch: &Value, flag: &str| {
        let args = launch["argv"].as_array().unwrap();
        args.iter()
            .position(|a| a == flag)
            .map(|at| args[at + 1].clone())
    };
    assert_eq!(
        native(&started[1], "--session-id"),
        native(&started[0], "--session-id")
    );
    assert!(native(&started[1], "--resume").is_none());
    h.turn(&id).await;
    assert_eq!(launches(&h).len(), 2);
    // Its switch is in the turn, in Claude Code's words.
    h.turn_saying(&id, "BUSY").await;
    let events = h
        .call("session.events", json!({"sessionId":id,"afterSeq":0}))
        .await
        .unwrap();
    let notice = events["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["event"]["type"] == "notice")
        .expect("the switch is recorded");
    assert_eq!(
        notice["event"]["text"],
        "Switched to haiku due to high demand for claude-opus-5-5"
    );
    assert_eq!(notice["event"]["level"], "warning");
    assert!(notice["turnId"].is_string());
    assert!(!h.root.path().join(".claude/settings.json").exists());
    // A reopen starts with it.
    h.stop().await;
    let (child, rpc) = Harness::launch(h.root.path(), false).await;
    h.child = child;
    h.rpc = rpc;
    let opened = h
        .call("session.open", json!({"sessionId":id}))
        .await
        .unwrap();
    assert_eq!(
        option(&opened["snapshot"]["configOptions"], "fallback_model")["currentValue"],
        "haiku"
    );
    let started = launches(&h);
    assert_eq!(
        flags_of(started.last().unwrap())["fallbackModel"],
        json!(["haiku"])
    );
    // The conversation's model becoming the fallback leaves none, and nothing to restart for.
    let changed = h.set(&id, "model", "haiku").await.unwrap();
    assert_eq!(
        option(&changed["configOptions"], "fallback_model")["currentValue"],
        "default"
    );
    let count = launches(&h).len();
    h.turn(&id).await;
    assert_eq!(launches(&h).len(), count);
    // Claude Code's own again: started once more without it.
    let changed = h.set(&id, "model", "default").await.unwrap();
    assert_eq!(
        option(&changed["configOptions"], "fallback_model")["currentValue"],
        "default"
    );
    h.turn(&id).await;
    let started = launches(&h);
    assert_eq!(started.len(), count + 1);
    // After messages, the same conversation is resumed.
    assert_eq!(
        native(started.last().unwrap(), "--resume"),
        native(&started[0], "--session-id")
    );
    assert!(
        flags_of(started.last().unwrap())
            .get("fallbackModel")
            .is_none()
    );
    h.stop().await;
}

#[tokio::test]
async fn unoffered_or_foreign_start_choices_refuse_and_old_initialize_still_works() {
    let mut h = Harness::new(true).await;
    let old=h.call("session.create",json!({"workspacePath":h.root.path(),"agent":"claude","transport":"native","reasoningEffort":"low"})).await.unwrap();
    assert!(
        !old["snapshot"]["configOptions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["id"] == "agent_variant" || o["id"] == "output_style")
    );
    assert!(h.call("session.create",json!({"workspacePath":h.root.path(),"agent":"codex","transport":"native","startChoices":{"agentVariant":"owned"}})).await.unwrap_err().contains("Claude Code"));
    assert!(h.call("session.create",json!({"workspacePath":h.root.path(),"agent":"claude","transport":"native","startChoices":{"outputStyle":"Concise"}})).await.is_err());
    h.stop().await;
}

#[tokio::test]
async fn unconfirmed_style_is_restored_or_omitted_rather_than_reported_as_applied() {
    let mut h = Harness::new(false).await;
    let created = h.create(json!({"outputStyle":"Concise"})).await;
    let id = created["snapshot"]["sessionId"].clone();
    assert!(
        h.set(&id, "output_style", "Ignored")
            .await
            .unwrap_err()
            .contains("readback")
    );
    assert_eq!(h.turn(&id).await, "AGENT= STYLE=Concise");
    std::fs::write(
        h.root.path().join("missing-style-readback"),
        b"owned fixture",
    )
    .unwrap();
    assert!(h.set(&id, "output_style", "Owned").await.is_err());
    let opened = h
        .call("session.open", json!({"sessionId":id}))
        .await
        .unwrap();
    assert!(
        !opened["snapshot"]["configOptions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["id"] == "output_style")
    );
    std::fs::remove_file(h.root.path().join("missing-style-readback")).unwrap();
    let changed = h.set(&id, "output_style", "Owned").await.unwrap();
    assert_eq!(
        option(&changed["configOptions"], "output_style")["currentValue"],
        "Owned"
    );
    h.stop().await;
}
#[tokio::test]
async fn style_command_uses_the_structured_route_and_a_running_turn_refuses_edits() {
    let mut h = Harness::new(false).await;
    let created = h
        .create(json!({"agentVariant":"owned","outputStyle":"Concise"}))
        .await;
    let id = created["snapshot"]["sessionId"].clone();
    let command = created["snapshot"]["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "output-style")
        .unwrap();
    assert_eq!(
        command["action"],
        json!({"type":"set_config_option","config_id":"output_style"})
    );
    h.call("turn.start", json!({"sessionId":id,"prompt":"HOLD"}))
        .await
        .unwrap();
    assert!(
        h.set(&id, "output_style", "Owned")
            .await
            .unwrap_err()
            .contains("turn is running")
    );
    assert!(
        !h.log()
            .iter()
            .any(|r| r["frame"]["request"]["settings"]["outputStyle"] == "Owned")
    );
    h.stop().await;
}
