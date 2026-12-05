//! Muse Code's `AGENTS.md` editor (`session.memoryFiles.*`): the files
//! Muse Code 1.4.24 was measured to read -- the person's, the
//! workspace's and each ancestor's to the Git root -- listed from the
//! filesystem, edited only over what was read. A stand-in serves the
//! conversation; the files are this test's own.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{process::Command, time::timeout};

async fn call(rpc: &RpcClient, method: &str, params: Value) -> Result<Value, String> {
    timeout(Duration::from_secs(30), rpc.call(method, params))
        .await
        .unwrap()
        .map_err(|error| error.to_string())
}

#[tokio::test]
async fn muse_agents_files_are_listed_and_edited_over_what_was_read() {
    let root = tempfile::tempdir().unwrap();
    let stand_in = root.path().join("muse");
    std::fs::write(&stand_in, include_str!("fixtures/muse-health.py")).unwrap();
    std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
    let repo = root.path().join("repo");
    let app = repo.join("app");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::create_dir(repo.join(".git")).unwrap();
    std::fs::write(repo.join("AGENTS.md"), "# Root rules\n").unwrap();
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
        json!({"agent":"muse","workspacePath":app,"transport":"msp"}),
    )
    .await
    .unwrap();
    let session = created["snapshot"]["sessionId"].clone();
    let listed = call(
        &rpc,
        "session.memoryFiles.read",
        json!({"sessionId":session}),
    )
    .await
    .unwrap();
    let files = listed["files"].as_array().unwrap();
    let user = files
        .iter()
        .find(|file| file["kind"] == "user")
        .expect("the person's AGENTS.md is listed");
    assert_eq!(
        user["path"],
        json!(
            root.path()
                .join("config/muse/AGENTS.md")
                .to_string_lossy()
                .into_owned()
        )
    );
    assert_eq!(user["exists"], false);
    let project = files
        .iter()
        .find(|file| file["kind"] == "project")
        .expect("the workspace's AGENTS.md is listed");
    let project_path = project["path"].clone();
    assert_eq!(project["exists"], false);
    let root_file = files
        .iter()
        .find(|file| file["kind"] == "other")
        .expect("the Git root's AGENTS.md is listed");
    assert_eq!(root_file["exists"], true);
    assert!(
        listed["autoMemory"]["status"]
            .as_str()
            .unwrap()
            .contains("does not report")
    );

    // Read, write over that reading, and read back what was written.
    let fresh = call(
        &rpc,
        "session.memoryFiles.readFile",
        json!({"sessionId":session,"path":project_path}),
    )
    .await
    .unwrap();
    assert_eq!(fresh["exists"], false);
    let saved = call(
        &rpc,
        "session.memoryFiles.writeFile",
        json!({"sessionId":session,"path":project_path,"content":"# App rules\nUse tabs.\n","expectedVersion":fresh["version"]}),
    )
    .await
    .unwrap();
    assert_eq!(saved["content"], "# App rules\nUse tabs.\n");
    assert_eq!(
        std::fs::read_to_string(app.join("AGENTS.md")).unwrap(),
        "# App rules\nUse tabs.\n"
    );
    // Over a stale reading: refused, the file kept.
    let stale = call(
        &rpc,
        "session.memoryFiles.writeFile",
        json!({"sessionId":session,"path":project_path,"content":"# Mine\n","expectedVersion":fresh["version"]}),
    )
    .await
    .unwrap_err();
    assert!(stale.contains("changed since it was opened"), "{stale}");
    assert_eq!(
        std::fs::read_to_string(app.join("AGENTS.md")).unwrap(),
        "# App rules\nUse tabs.\n"
    );
    // A file the listing never named is not edited.
    let unlisted = call(
        &rpc,
        "session.memoryFiles.writeFile",
        json!({"sessionId":session,"path":root.path().join("elsewhere.md").to_string_lossy(),"content":"x","expectedVersion":"absent"}),
    )
    .await
    .unwrap_err();
    assert!(unlisted.contains("not one the Agent listed"), "{unlisted}");
    // No auto memory to switch.
    let switched = call(
        &rpc,
        "session.memoryFiles.setAutoMemory",
        json!({"sessionId":session,"enabled":true}),
    )
    .await
    .unwrap_err();
    assert!(switched.contains("cannot be switched"), "{switched}");
}
