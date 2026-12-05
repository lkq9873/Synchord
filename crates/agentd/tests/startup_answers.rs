//! What the desktop asks for as it opens: the Agents, from the last discovery
//! while a new one runs, one Agent's account at a time, and the projects,
//! which a folder can join before it has a conversation.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{process::Command, time::timeout};

struct Service {
    root: tempfile::TempDir,
    rpc: RpcClient,
    child: tokio::process::Child,
}

impl Service {
    async fn start() -> Self {
        let root = tempfile::tempdir().unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
        command
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("SYNCHORD_STATE_DIR", root.path().join("state"));
        // The peers of the handoff test answer discovery and run no model.
        for (kind, filename) in [
            ("CODEX", "codex"),
            ("CLAUDE", "claude"),
            ("GROK", "grok"),
            ("MUSE", "muse"),
            ("ANTIGRAVITY", "agy"),
        ] {
            let path = root.path().join(filename);
            std::fs::write(&path, include_str!("fixtures/turn-handoff.py")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            command.env(format!("SYNCHORD_{kind}_PATH"), path);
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
        Self { root, rpc, child }
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        timeout(Duration::from_secs(30), self.rpc.call(method, params))
            .await
            .unwrap_or_else(|_| panic!("agentd did not answer {method}"))
            .map_err(|error| error.to_string())
    }

    async fn stop(mut self) {
        self.call("agentd.shutdown", json!({})).await.unwrap();
        timeout(Duration::from_secs(5), self.child.wait())
            .await
            .unwrap()
            .unwrap();
    }
}

#[tokio::test]
async fn the_agents_come_from_the_last_discovery_when_asked_and_fresh_otherwise() {
    let service = Service::start().await;
    // Nothing saved yet: asking for the saved answer discovers.
    let first = service
        .call("agent.list", json!({"cached": true}))
        .await
        .unwrap();
    assert!(first.get("cachedAtUnixMs").is_none(), "{first}");
    assert_eq!(first["agents"].as_array().unwrap().len(), 5);

    let saved = service
        .call("agent.list", json!({"cached": true}))
        .await
        .unwrap();
    assert!(saved["cachedAtUnixMs"].as_u64().unwrap() > 0);
    assert_eq!(saved["agents"], first["agents"]);

    let fresh = service.call("agent.list", json!({})).await.unwrap();
    assert!(fresh.get("cachedAtUnixMs").is_none());
    service.stop().await;
}

#[tokio::test]
async fn an_agents_account_is_read_on_its_own() {
    let service = Service::start().await;
    // Muse's reading starts nothing, so this asks no fixture for an account.
    let read = service
        .call("agent.health", json!({"agents": ["muse"]}))
        .await
        .unwrap();
    let agents = read["agents"].as_array().unwrap();
    assert_eq!(agents.len(), 1, "{read}");
    assert_eq!(agents[0]["id"], "muse");
    service.stop().await;
}

#[tokio::test]
async fn a_folder_joins_the_projects_before_its_first_conversation_and_can_leave() {
    let service = Service::start().await;
    let folder = service.root.path().join("project");
    std::fs::create_dir(&folder).unwrap();
    let missing = service.root.path().join("no-such-folder");

    let refused = service
        .call("project.add", json!({"workspacePath": missing}))
        .await
        .unwrap_err();
    assert!(refused.contains("is not a folder"), "{refused}");

    let added = service
        .call("project.add", json!({"workspacePath": folder}))
        .await
        .unwrap();
    assert_eq!(added["project"]["workspacePath"], json!(folder));
    let state = service.call("state.snapshot", json!({})).await.unwrap();
    assert_eq!(state["projects"][0]["workspacePath"], json!(folder));

    let removed = service
        .call("project.remove", json!({"workspacePath": folder}))
        .await
        .unwrap();
    assert_eq!(removed["removed"], true);
    let state = service.call("state.snapshot", json!({})).await.unwrap();
    assert_eq!(state["projects"], json!([]));
    assert!(folder.is_dir(), "the folder itself stays");
    service.stop().await;
}

#[tokio::test]
async fn named_projects_keep_primary_identity_and_index_compatibility() {
    let service = Service::start().await;
    let primary = service.root.path().join("primary");
    let extra = service.root.path().join("extra");
    std::fs::create_dir(&primary).unwrap();
    std::fs::create_dir(&extra).unwrap();
    assert!(
        service
            .call(
                "project.add",
                json!({"workspacePath":primary,"name":"","folders":[primary,extra]})
            )
            .await
            .is_err()
    );
    assert_eq!(
        service.call("state.snapshot", json!({})).await.unwrap()["projects"],
        json!([])
    );
    let added = service
        .call(
            "project.add",
            json!({"workspacePath":primary,"name":"Two folders","folders":[primary,extra]}),
        )
        .await
        .unwrap();
    let id = &added["project"]["workspaceRoot"];
    assert_eq!(added["project"]["folders"], json!([primary, extra]));
    let index_path = service.root.path().join("state/state.json");
    let before = std::fs::read(&index_path).unwrap();
    let renamed = service
        .call(
            "project.update",
            json!({"workspaceRoot":id,"name":"Renamed"}),
        )
        .await
        .unwrap();
    assert_eq!(renamed["project"]["name"], "Renamed");
    assert_eq!(std::fs::read(&index_path).unwrap(), before);
    for folders in [
        json!([extra, primary]),
        json!([primary, primary]),
        json!([primary, service.root.path().join("missing")]),
    ] {
        assert!(
            service
                .call(
                    "project.update",
                    json!({"workspaceRoot":id,"folders":folders})
                )
                .await
                .is_err()
        );
    }
    let state = service.call("state.snapshot", json!({})).await.unwrap();
    assert_eq!(state["projects"][0]["name"], "Renamed");
    assert_eq!(state["projects"][0]["folders"], json!([primary, extra]));
    service
        .call("project.remove", json!({"workspacePath":primary}))
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_dir(service.root.path().join("state/project-details"))
            .unwrap()
            .count(),
        0
    );
    service.stop().await;
}
