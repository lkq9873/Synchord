#![cfg(unix)]

use std::{path::PathBuf, process::Stdio, time::Duration};

use serde_json::json;
use synchord_protocol::{RpcInbound, connect_rpc};
use tokio::{process::Command, time::timeout};

#[tokio::test]
async fn desktop_sign_in_uses_the_existing_terminal_and_shared_server() {
    sign_in(false).await;
}

/// The user signed in on the installed 1.9.0 and the terminal said nothing:
/// the server kept the sign-in, and its answer to Login had not come.
#[tokio::test]
async fn the_terminal_says_signed_in_when_the_server_is_although_login_has_not_answered() {
    sign_in(true).await;
}

async fn sign_in(silent: bool) {
    let root = tempfile::tempdir().unwrap();
    if silent {
        std::fs::write(root.path().join("fixture-login-silent"), "").unwrap();
    }
    let fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/antigravity-server.py");
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root.path())
        .env("SYNCHORD_STATE_DIR", root.path().join("state"))
        .env("SYNCHORD_ANTIGRAVITY_SERVER_PATH", fixture)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (rpc, mut inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    let health = rpc
        .call("agent.health", json!({"agents":["antigravity"]}))
        .await
        .unwrap();
    assert_eq!(health["agents"][0]["auth"], "signed_out");
    let started = rpc
        .call(
            "agent.auth.start",
            json!({"agent":"antigravity", "action":"sign_in", "cols":80, "rows":24}),
        )
        .await
        .unwrap();
    let terminal = &started["terminalId"];
    let output = timeout(Duration::from_secs(10), async {
        let mut output = Vec::new();
        while let Some(frame) = inbox.recv().await {
            if let RpcInbound::Notification(notification) = frame {
                if notification.params["terminalId"] != *terminal {
                    continue;
                }
                if notification.method == "terminal.output" {
                    let chunk: Vec<u8> =
                        serde_json::from_value(notification.params["data"].clone()).unwrap();
                    output.extend(chunk);
                } else if notification.method == "terminal.exit" {
                    assert_eq!(notification.params["exitCode"], 0, "{notification:?}");
                    break;
                }
            }
        }
        String::from_utf8_lossy(&output).into_owned()
    })
    .await
    .unwrap();
    assert!(output.contains("https://accounts.google.com/"), "{output}");
    assert!(output.contains("sign-in succeeded"), "{output}");
    let health = rpc
        .call("agent.health", json!({"agents":["antigravity"]}))
        .await
        .unwrap();
    assert_eq!(health["agents"][0]["auth"], "signed_in");
    assert_eq!(health["agents"][0]["subscription"], "Google AI Pro");
    assert_eq!(health["agents"][0]["quotas"][0]["remainingPercent"], 80);
    assert!(
        health["agents"][0]["quotas"][2]
            .get("remainingPercent")
            .is_none()
    );
    assert_eq!(
        std::fs::read_to_string(root.path().join("fixture-starts"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    assert!(!root.path().join(".gemini/config/config.json").exists());
    let requests = std::fs::read_to_string(root.path().join("fixture-requests")).unwrap();
    assert!(!requests.contains("AuthLogout") && !requests.contains("JetboxWriteState"));
    rpc.call("agentd.shutdown", json!({})).await.unwrap();
    assert!(
        timeout(Duration::from_secs(10), child.wait())
            .await
            .unwrap()
            .unwrap()
            .success()
    );
}
