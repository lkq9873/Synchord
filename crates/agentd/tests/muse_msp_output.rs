//! A Muse Code tool's whole output, where its row shows less: the row counts
//! what it does not show, and `session.readToolOutput` reads the rest a page
//! at a time from what Muse stores (`item/readOutput`). A stand-in built from
//! Muse Code 1.4.2's stable MSP export; no model.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{process::Command, time::timeout};

async fn call(rpc: &RpcClient, method: &str, params: Value) -> Result<Value, String> {
    timeout(Duration::from_secs(20), rpc.call(method, params))
        .await
        .unwrap()
        .map_err(|error| error.to_string())
}

#[tokio::test]
async fn a_tools_whole_output_is_read_page_by_page() {
    let root = tempfile::tempdir().unwrap();
    let stand_in = root.path().join("muse");
    std::fs::write(&stand_in, include_str!("fixtures/muse-output.py")).unwrap();
    std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root.path())
        .env("XDG_CONFIG_HOME", root.path().join("config"))
        .env("SYNCHORD_STATE_DIR", root.path().join("state"))
        .env("SYNCHORD_MUSE_PATH", &stand_in)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (rpc, mut inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    tokio::spawn(async move { while inbox.recv().await.is_some() {} });
    let created = call(
        &rpc,
        "session.create",
        json!({"agent":"muse","workspacePath":root.path(),"transport":"msp"}),
    )
    .await
    .unwrap();
    let session = created["snapshot"]["sessionId"].clone();
    call(
        &rpc,
        "turn.start",
        json!({"sessionId":session,"prompt":"Count."}),
    )
    .await
    .unwrap();
    let row = timeout(Duration::from_secs(10), async {
        loop {
            let events = call(
                &rpc,
                "session.events",
                json!({"sessionId":session,"afterSeq":0}),
            )
            .await
            .unwrap();
            if let Some(row) = events["events"]
                .as_array()
                .unwrap()
                .iter()
                .rev()
                .find(|event| {
                    event["event"]["type"] == "tool_call"
                        && event["event"]["detail"]["output"]["omittedBytes"].is_u64()
                })
            {
                return row["event"].clone();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the row says how much it does not show");
    let full: String = (1..=300_000).map(|n| format!("line {n}\n")).collect();
    let shown = row["detail"]["output"]["text"].as_str().unwrap().len() as u64;
    assert_eq!(
        row["detail"]["output"]["omittedBytes"].as_u64().unwrap(),
        full.len() as u64 - shown
    );

    let mut read = String::new();
    let mut offset = 0;
    let mut pages = 0;
    loop {
        let page = call(
            &rpc,
            "session.readToolOutput",
            json!({"sessionId":session,"toolCallId":row["tool_call_id"],"offset":offset}),
        )
        .await
        .unwrap();
        read.push_str(page["text"].as_str().unwrap());
        offset = page["nextOffset"].as_u64().unwrap();
        pages += 1;
        if page["end"] == true {
            break;
        }
    }
    assert_eq!(read, full);
    assert_eq!(pages, full.len().div_ceil(1024 * 1024));

    let unknown = call(
        &rpc,
        "session.readToolOutput",
        json!({"sessionId":session,"toolCallId":"muse-other","offset":0}),
    )
    .await
    .unwrap_err();
    assert!(unknown.contains("keeps no whole output"), "{unknown}");
}

#[tokio::test]
async fn a_shell_command_runs_in_a_turn_that_ends_with_it() {
    let root = tempfile::tempdir().unwrap();
    let stand_in = root.path().join("muse");
    std::fs::write(&stand_in, include_str!("fixtures/muse-output.py")).unwrap();
    std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root.path())
        .env("XDG_CONFIG_HOME", root.path().join("config"))
        .env("SYNCHORD_STATE_DIR", root.path().join("state"))
        .env("SYNCHORD_MUSE_PATH", &stand_in)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (rpc, mut inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    tokio::spawn(async move { while inbox.recv().await.is_some() {} });
    let created = call(
        &rpc,
        "session.create",
        json!({"agent":"muse","workspacePath":root.path(),"transport":"msp"}),
    )
    .await
    .unwrap();
    let session = created["snapshot"]["sessionId"].clone();
    let started = call(
        &rpc,
        "turn.start",
        json!({"sessionId":session,"prompt":"! echo hello"}),
    )
    .await
    .unwrap();
    let turn = started["turnId"].clone();
    let events = timeout(Duration::from_secs(10), async {
        loop {
            let events = call(
                &rpc,
                "session.events",
                json!({"sessionId":session,"afterSeq":0}),
            )
            .await
            .unwrap()["events"]
                .as_array()
                .unwrap()
                .clone();
            if events
                .iter()
                .any(|event| event["event"]["type"] == "turn_completed")
            {
                return events;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the shell's turn ends");
    let of_turn: Vec<&Value> = events
        .iter()
        .filter(|event| event["turnId"] == turn)
        .collect();
    assert_eq!(of_turn[0]["event"]["prompt"], "! echo hello");
    let row = of_turn
        .iter()
        .rev()
        .find(|event| event["event"]["type"] == "tool_call")
        .expect("the command is a row");
    assert_eq!(row["event"]["status"], "completed");
    assert_eq!(row["event"]["detail"]["command"], "echo hello");
    assert_eq!(row["event"]["detail"]["output"]["text"], "hello\n");
    assert_eq!(row["event"]["detail"]["exit_code"], 0);
    let completed = of_turn.last().unwrap();
    assert_eq!(completed["event"]["type"], "turn_completed");
    assert_eq!(completed["event"]["status"], "completed");
}

#[tokio::test]
async fn a_running_shell_command_stops_and_the_conversation_goes_on() {
    let root = tempfile::tempdir().unwrap();
    let stand_in = root.path().join("muse");
    std::fs::write(&stand_in, include_str!("fixtures/muse-output.py")).unwrap();
    std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root.path())
        .env("XDG_CONFIG_HOME", root.path().join("config"))
        .env("SYNCHORD_STATE_DIR", root.path().join("state"))
        .env("SYNCHORD_MUSE_PATH", &stand_in)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (rpc, mut inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    tokio::spawn(async move { while inbox.recv().await.is_some() {} });
    let created = call(
        &rpc,
        "session.create",
        json!({"agent":"muse","workspacePath":root.path(),"transport":"msp"}),
    )
    .await
    .unwrap();
    let session = created["snapshot"]["sessionId"].clone();
    let started = call(
        &rpc,
        "turn.start",
        json!({"sessionId":session,"prompt":"! sleep 300"}),
    )
    .await
    .unwrap();
    let turn = started["turnId"].clone();
    // The command is running: its row is in progress and no turn has ended.
    timeout(Duration::from_secs(10), async {
        loop {
            let events = call(
                &rpc,
                "session.events",
                json!({"sessionId":session,"afterSeq":0}),
            )
            .await
            .unwrap()["events"]
                .as_array()
                .unwrap()
                .clone();
            if events.iter().any(|event| {
                event["turnId"] == turn
                    && event["event"]["type"] == "tool_call"
                    && event["event"]["status"] == "in_progress"
            }) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the shell command is running");
    // Muse runs it outside any turn of its own and knows it only by the
    // command id Synchord gave it: the stop must name that, not Synchord's
    // turn id, or Muse refuses it `missing_run` and the command runs on
    // (measured on Muse Code 1.4.24).
    let stopped = call(
        &rpc,
        "turn.cancel",
        json!({"sessionId":session,"turnId":turn}),
    )
    .await
    .unwrap();
    assert_eq!(
        stopped["cancelled"], true,
        "the stop is accepted: {stopped}"
    );
    let events = timeout(Duration::from_secs(10), async {
        loop {
            let events = call(
                &rpc,
                "session.events",
                json!({"sessionId":session,"afterSeq":0}),
            )
            .await
            .unwrap()["events"]
                .as_array()
                .unwrap()
                .clone();
            if events
                .iter()
                .any(|event| event["turnId"] == turn && event["event"]["type"] == "turn_completed")
            {
                return events;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the stopped shell's turn ends");
    let of_turn: Vec<&Value> = events
        .iter()
        .filter(|event| event["turnId"] == turn)
        .collect();
    let row = of_turn
        .iter()
        .rev()
        .find(|event| event["event"]["type"] == "tool_call")
        .expect("the command is a row");
    assert_eq!(row["event"]["status"], "cancelled");
    assert_eq!(of_turn.last().unwrap()["event"]["type"], "turn_completed");
    assert_eq!(of_turn.last().unwrap()["event"]["status"], "cancelled");
    // The conversation takes the next message.
    call(
        &rpc,
        "turn.start",
        json!({"sessionId":session,"prompt":"Count."}),
    )
    .await
    .unwrap();
    timeout(Duration::from_secs(10), async {
        loop {
            let events = call(
                &rpc,
                "session.events",
                json!({"sessionId":session,"afterSeq":0}),
            )
            .await
            .unwrap()["events"]
                .as_array()
                .unwrap()
                .clone();
            let completed = events
                .iter()
                .filter(|event| event["event"]["type"] == "turn_completed")
                .count();
            if completed >= 2 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the next turn completes after the stop");
}
