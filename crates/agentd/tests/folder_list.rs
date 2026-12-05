//! `folder.list` through the real service: the desktop's New project card
//! lists WSL's folders with it, from WSL's own paths.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{process::Command, time::timeout};

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Result<Value, String> {
    timeout(Duration::from_secs(10), client.call(method, params))
        .await
        .expect("the service answered")
        .map_err(|error| error.to_string())
}

#[tokio::test]
async fn lists_a_folders_folders_and_starts_at_home() {
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(home.path().join("projects/Synchord")).unwrap();
    std::fs::create_dir(home.path().join(".cache")).unwrap();
    std::fs::write(home.path().join("notes.txt"), "a file").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", home.path())
        .env("SYNCHORD_STATE_DIR", home.path().join(".state"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (client, _inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    rpc(
        &client,
        "agentd.initialize",
        json!({"clientCapabilities": {}}),
    )
    .await
    .unwrap();

    // No folder named: the home of the user the service runs as.
    let listed = rpc(&client, "folder.list", json!({})).await.unwrap();
    assert_eq!(listed["path"], home.path().to_str().unwrap());
    let folders: Vec<(String, bool)> = listed["folders"]
        .as_array()
        .unwrap()
        .iter()
        .map(|folder| {
            (
                folder["name"].as_str().unwrap().to_owned(),
                folder["hidden"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        folders,
        [
            (".cache".to_owned(), true),
            (".state".to_owned(), true),
            ("projects".to_owned(), false)
        ]
    );
    assert_eq!(listed["truncated"], false);

    // One level down, by the path it answered, and its parent back up.
    let projects = listed["folders"][2]["path"].clone();
    let inside = rpc(&client, "folder.list", json!({"path": projects}))
        .await
        .unwrap();
    assert_eq!(inside["folders"][0]["name"], "Synchord");
    assert_eq!(inside["parent"], home.path().to_str().unwrap());

    // A path the Agents cannot use, and a file, are refused with a reason.
    let relative = rpc(&client, "folder.list", json!({"path": "projects"}))
        .await
        .unwrap_err();
    assert!(relative.contains("invalid params"), "{relative}");
    let file = rpc(
        &client,
        "folder.list",
        json!({"path": home.path().join("notes.txt")}),
    )
    .await
    .unwrap_err();
    assert!(file.contains("is not a folder"), "{file}");

    rpc(&client, "agentd.shutdown", json!({})).await.unwrap();
    let _ = timeout(Duration::from_secs(3), child.wait()).await;
}
