//! Grok Build's fine-grained permission rules (`agent.permissions.*`) against
//! the local stand-in in an isolated temporary `HOME`. No real credentials,
//! model or live Grok are used.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbox, connect_rpc};
use tokio::{process::Command, time::timeout};

struct Harness {
    root: tempfile::TempDir,
    child: tokio::process::Child,
    client: RpcClient,
    inbox: RpcInbox,
    workspace: std::path::PathBuf,
}

impl Harness {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let workspace = root.path().join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        let fixture = root.path().join("grok-fixture");
        std::fs::write(&fixture, include_str!("fixtures/grok-controls.py")).unwrap();
        std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_GROK_PATH", &fixture)
            .env("SYNCHORD_SESSION_LAUNCH_TIMEOUT_MS", "20000")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        Self {
            root,
            child,
            client,
            inbox,
            workspace,
        }
    }

    fn drain(&mut self) {
        while self.inbox.try_recv().is_some() {}
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Value {
    timeout(Duration::from_secs(25), client.call(method, params))
        .await
        .expect("the call returns")
        .unwrap_or_else(|error| panic!("{method} failed: {error}"))
}

async fn try_rpc(client: &RpcClient, method: &str, params: Value) -> Result<Value, String> {
    timeout(Duration::from_secs(25), client.call(method, params))
        .await
        .map_err(|_| format!("{method} client wait timed out"))?
        .map_err(|error| error.to_string())
}

#[tokio::test]
async fn grok_permission_rules_round_trip_user_and_project_preserve_comments_and_wire_slash_command()
 {
    let mut h = Harness::new().await;
    let grok_home = h.root.path().join(".grok");
    std::fs::create_dir_all(&grok_home).unwrap();
    let user_config = grok_home.join("config.toml");
    std::fs::write(
        &user_config,
        "\
# user header comment
[features]
feedback = false # keep inline

[permission]
# user rules comment
deny = [
  \"Bash(rm -rf *)\", # keep rm comment
]
rules = [
  { action = \"allow\", tool = \"read\", pattern = \"src/**\" }, # keep struct comment
]

[compat.claude]
skills = true
",
    )
    .unwrap();

    // 1. Initial read: local unavailable, project untrusted (`applied: false`), user `applied: true`.
    let initial = rpc(
        &h.client,
        "agent.permissions.read",
        json!({"agent": "grok", "workspacePath": h.workspace}),
    )
    .await;
    assert_eq!(initial["agent"], "grok");
    assert!(
        initial["note"]
            .as_str()
            .unwrap()
            .contains("session/new or session/load")
    );
    let files = initial["files"].as_array().unwrap();
    assert_eq!(files.len(), 3);
    assert_eq!(files[0]["scope"], "local");
    assert_eq!(files[0]["applied"], false);
    assert!(
        files[0]["unreadable"]
            .as_str()
            .unwrap()
            .contains("config.local.toml")
    );
    assert_eq!(files[1]["scope"], "project");
    assert_eq!(files[1]["exists"], false);
    assert_eq!(files[1]["applied"], false);
    assert_eq!(files[2]["scope"], "user");
    assert_eq!(files[2]["exists"], true);
    assert_eq!(files[2]["applied"], true);
    assert_eq!(files[2]["deny"], json!(["Bash(rm -rf *)"]));
    assert_eq!(
        files[2]["rules"],
        json!([{"action": "allow", "tool": "read", "pattern": "src/**"}])
    );

    // 2. Refusals: local scope, additionalDirectories, and unrecognized rule tools.
    let local_err = try_rpc(
        &h.client,
        "agent.permissions.change",
        json!({
            "agent": "grok",
            "workspacePath": h.workspace,
            "scope": "local",
            "behavior": "allow",
            "rule": "Bash(git *)"
        }),
    )
    .await
    .unwrap_err();
    assert!(local_err.contains("config.local.toml"), "{local_err}");

    let dir_err = try_rpc(
        &h.client,
        "agent.permissions.directory",
        json!({
            "agent": "grok",
            "workspacePath": h.workspace,
            "scope": "user",
            "directory": "/tmp"
        }),
    )
    .await
    .unwrap_err();
    assert!(
        dir_err.contains("does not support additional directories"),
        "{dir_err}"
    );

    for bad in ["UnknownTool(foo)", "Bash()", "command(git diff)"] {
        let err = try_rpc(
            &h.client,
            "agent.permissions.change",
            json!({
                "agent": "grok",
                "workspacePath": h.workspace,
                "scope": "user",
                "behavior": "allow",
                "rule": bad
            }),
        )
        .await
        .unwrap_err();
        assert!(err.contains("recognized tool name"), "{bad}: {err}");
    }

    let bad_struct = try_rpc(
        &h.client,
        "agent.permissions.change",
        json!({
            "agent": "grok",
            "workspacePath": h.workspace,
            "scope": "user",
            "behavior": "allow",
            "structuredRule": {"action": "allow", "tool": "write", "pattern": "*.md"}
        }),
    )
    .await
    .unwrap_err();
    assert!(
        bad_struct.contains("structured permission rule"),
        "{bad_struct}"
    );

    // 3. Add compact & structured rules to user config.toml, move across behaviors, and verify comments/order stay intact.
    let after_user_allow = rpc(
        &h.client,
        "agent.permissions.change",
        json!({
            "agent": "grok",
            "workspacePath": h.workspace,
            "scope": "user",
            "behavior": "allow",
            "rule": "Bash(git *)"
        }),
    )
    .await;
    assert_eq!(
        after_user_allow["files"][2]["allow"],
        json!(["Bash(git *)"])
    );

    let moved_to_ask = rpc(
        &h.client,
        "agent.permissions.change",
        json!({
            "agent": "grok",
            "workspacePath": h.workspace,
            "scope": "user",
            "behavior": "ask",
            "rule": "Bash(git *)"
        }),
    )
    .await;
    assert_eq!(moved_to_ask["files"][2]["allow"], json!([]));
    assert_eq!(moved_to_ask["files"][2]["ask"], json!(["Bash(git *)"]));

    let after_user_struct = rpc(
        &h.client,
        "agent.permissions.change",
        json!({
            "agent": "grok",
            "workspacePath": h.workspace,
            "scope": "user",
            "behavior": "deny",
            "structuredRule": {
                "action": "deny",
                "tool": "agentmessage",
                "pattern": "*"
            }
        }),
    )
    .await;
    assert_eq!(
        after_user_struct["files"][2]["rules"],
        json!([
            {"action": "allow", "tool": "read", "pattern": "src/**"},
            {"action": "deny", "tool": "agentmessage", "pattern": "*"}
        ])
    );

    let disk_user = std::fs::read_to_string(&user_config).unwrap();
    assert!(
        disk_user.contains("# user header comment\n[features]\nfeedback = false # keep inline\n")
    );
    assert!(disk_user.contains("\"Bash(rm -rf *)\", # keep rm comment\n"));
    assert!(disk_user.contains(
        "{ action = \"allow\", tool = \"read\", pattern = \"src/**\" }, # keep struct comment\n"
    ));
    assert!(disk_user.contains("[compat.claude]\nskills = true\n"));

    // 4. Project `.grok/config.toml` edits + `trusted_folders.toml` flipping `applied: true`.
    std::fs::write(
        grok_home.join("trusted_folders.toml"),
        format!(
            "[folders.\"{}\"]\ntrusted = true\ndecided_at = 1795401630\n",
            h.workspace.display()
        ),
    )
    .unwrap();
    let after_proj = rpc(
        &h.client,
        "agent.permissions.change",
        json!({
            "agent": "grok",
            "workspacePath": h.workspace,
            "scope": "project",
            "behavior": "deny",
            "rule": "AgentMessage(*)"
        }),
    )
    .await;
    assert_eq!(after_proj["files"][1]["exists"], true);
    assert_eq!(after_proj["files"][1]["applied"], true);
    assert_eq!(after_proj["files"][1]["deny"], json!(["AgentMessage(*)"]));

    // Removing the only rule from project `.grok/config.toml` leaves a clean empty file.
    let cleared_proj = rpc(
        &h.client,
        "agent.permissions.change",
        json!({
            "agent": "grok",
            "workspacePath": h.workspace,
            "scope": "project",
            "behavior": "deny",
            "rule": "AgentMessage(*)",
            "remove": true
        }),
    )
    .await;
    assert_eq!(cleared_proj["files"][1]["deny"], json!([]));
    assert_eq!(
        std::fs::read_to_string(h.workspace.join(".grok/config.toml")).unwrap(),
        ""
    );

    // 5. `/permissions` (and `/permission-rules`) command on a live Grok conversation.
    h.drain();
    let created = rpc(
        &h.client,
        "session.create",
        json!({"workspacePath": h.workspace, "agent": "grok"}),
    )
    .await;
    let session = created["snapshot"]["sessionId"].clone();
    let perm_cmd = created["snapshot"]["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|cmd| cmd["name"] == "permissions")
        .expect("/permissions command advertised");
    assert_eq!(perm_cmd["action"]["type"], "manage_permissions");
    assert_eq!(perm_cmd["aliases"], json!(["permission-rules"]));

    for slash in ["/permissions", "/permission-rules"] {
        let refused = try_rpc(
            &h.client,
            "turn.start",
            json!({"sessionId": session, "prompt": slash}),
        )
        .await
        .unwrap_err();
        assert!(
            refused.contains("agent.permissions.read"),
            "{slash}: {refused}"
        );
    }
}
