//! A Codex turn that spawns a subagent, through production dispatch. Codex
//! 0.155.1 sends the child thread's own turn, deltas, items and token
//! readings to the client holding the parent; only the parent's words and its
//! collaboration items belong to this conversation. An owned stand-in built
//! from the installed app-server's measured traffic; no model.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::connect_rpc;
use tokio::{
    process::Command,
    time::{sleep, timeout},
};

/// The parent turn's events after a turn that spawned a subagent.
async fn delegated_turn(multi_agent: &str) -> (Value, Vec<Value>) {
    let root = tempfile::tempdir().unwrap();
    let stand_in = root.path().join("codex");
    std::fs::write(&stand_in, include_str!("fixtures/codex-subagents.py")).unwrap();
    std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root.path())
        .env("XDG_CONFIG_HOME", root.path().join("config"))
        .env("SYNCHORD_STATE_DIR", root.path().join("state"))
        .env("SYNCHORD_CODEX_PATH", &stand_in)
        .env("MULTI_AGENT", multi_agent)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (rpc, mut inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    tokio::spawn(async move { while inbox.recv().await.is_some() {} });
    let call = |method: &'static str, params: Value| {
        let rpc = rpc.clone();
        async move {
            timeout(Duration::from_secs(20), rpc.call(method, params))
                .await
                .unwrap()
                .unwrap()
        }
    };
    let created = call(
        "session.create",
        json!({"agent":"codex","workspacePath":root.path(),"transport":"native"}),
    )
    .await;
    let session = created["snapshot"]["sessionId"].clone();
    let started = call(
        "turn.start",
        json!({"sessionId":session,"prompt":"Count the files with a helper"}),
    )
    .await;
    let turn = started["turnId"].clone();
    let events = timeout(Duration::from_secs(10), async {
        loop {
            let events =
                call("session.events", json!({"sessionId":session,"afterSeq":0})).await["events"]
                    .as_array()
                    .unwrap()
                    .clone();
            if events
                .iter()
                .any(|event| event["event"]["type"] == "turn_completed")
            {
                return events;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let _ = call("agentd.shutdown", json!({})).await;
    let _ = timeout(Duration::from_secs(5), child.wait()).await;
    (turn, events)
}

fn of<'a>(events: &'a [Value], kind: &str) -> Vec<&'a Value> {
    events
        .iter()
        .filter(|event| event["event"]["type"] == kind)
        .collect()
}

/// The child's words, thinking, plan, error and token reading stay out; the
/// parent's own reply and reading remain.
fn assert_only_the_parent_speaks(turn: &Value, events: &[Value]) {
    let of = |kind: &str| of(events, kind);
    // One turn: the child's turn began and ended nothing here.
    assert_eq!(of("turn_started").len(), 1);
    assert_eq!(of("turn_completed").len(), 1);
    assert_eq!(&of("turn_completed")[0]["turnId"], turn);
    assert_eq!(
        of("turn_completed")[0]["event"]["status"],
        "completed",
        "the child's error did not fail the parent"
    );
    let text: String = of("agent_message_chunk")
        .iter()
        .map(|event| event["event"]["text"].as_str().unwrap())
        .collect();
    assert_eq!(text, "The subagent counted 3 files.");
    assert!(of("agent_thought_chunk").is_empty());
    assert!(of("plan_updated").is_empty());
    assert!(of("protocol_error").is_empty());
    let usage: Vec<u64> = of("context_usage")
        .iter()
        .map(|event| event["event"]["used"].as_u64().unwrap())
        .collect();
    assert_eq!(usage, [100]);
}

fn last_tool(events: &[Value], title: &str) -> Value {
    of(events, "tool_call")
        .iter()
        .rev()
        .find(|event| event["event"]["title"] == title)
        .map(|event| event["event"].clone())
        .unwrap_or_else(|| panic!("{title}: {:#?}", of(events, "tool_call")))
}

#[tokio::test]
async fn a_subagents_own_traffic_stays_out_of_the_parent_turn() {
    let (turn, events) = delegated_turn("v1").await;
    assert_only_the_parent_speaks(&turn, &events);
    // The parent's collaboration items say what the subagent was asked and
    // what it returned.
    let spawn = last_tool(&events, "Spawn agent");
    assert_eq!(spawn["kind"], "agent");
    assert_eq!(spawn["detail"]["input"]["text"], "Count the files");
    let wait = last_tool(&events, "Wait for agents");
    assert_eq!(wait["status"], "completed");
    assert_eq!(
        wait["detail"]["output"]["text"],
        "completed: There are 3 files."
    );
}

/// The v2 tools (the default models' own) report a subagent by its path as it
/// starts and finishes; the finished row carries the child's last reply,
/// which its `wait` does not.
#[tokio::test]
async fn a_v2_subagent_is_shown_by_its_path_with_its_final_reply() {
    let (turn, events) = delegated_turn("v2").await;
    assert_only_the_parent_speaks(&turn, &events);
    let started = last_tool(&events, "Spawned agent /root/counter");
    assert_eq!(started["kind"], "agent");
    assert_eq!(started["status"], "completed");
    let finished = last_tool(&events, "Agent /root/counter finished");
    assert_eq!(finished["detail"]["output"]["text"], "There are 3 files.");
    let wait = last_tool(&events, "Wait for agents");
    assert_eq!(wait["status"], "completed");
    assert!(
        wait.get("detail").is_none() || wait["detail"].is_null(),
        "{wait}"
    );
}
