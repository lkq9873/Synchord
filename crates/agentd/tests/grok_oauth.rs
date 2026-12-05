//! Grok Build's MCP sign-in against the local stand-in. The address is
//! shown on the conversation's card. Nothing here, and nothing in agentd,
//! opens it. No credentials, model or live Grok are used.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use synchord_protocol::{RpcClient, RpcId, RpcInbound, RpcInbox, connect_rpc};
use tokio::{net::TcpListener, process::Command, time::timeout};

struct Harness {
    root: tempfile::TempDir,
    child: tokio::process::Child,
    client: RpcClient,
    inbox: RpcInbox,
    workspace: PathBuf,
    hits: Arc<AtomicUsize>,
    url: String,
}

impl Harness {
    async fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(AtomicUsize::new(0));
        let counting = Arc::clone(&hits);
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                counting.fetch_add(1, Ordering::SeqCst);
                let _ = tokio::io::AsyncReadExt::read(&mut socket, &mut [0; 512]).await;
            }
        });
        let url = format!("http://127.0.0.1:{port}/authorize");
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
            .env("SYNCHORD_SESSION_LAUNCH_TIMEOUT_MS", "30000")
            .env("FIXTURE_OAUTH_URL", &url)
            .env("FIXTURE_MCP_URL", format!("http://127.0.0.1:{port}/mcp"))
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
            hits,
            url,
        }
    }

    fn drain(&mut self) {
        while self.inbox.try_recv().is_some() {}
    }

    fn lines(&self, name: &str) -> Vec<Value> {
        let path = self.root.path().join(name);
        std::fs::read_to_string(&path)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }

    async fn wait_lines(&self, name: &str, expected: usize) -> Vec<Value> {
        // On `decline`, `agent.extension.signIn` completes from `agentd` while
        // the stand-in Python process asynchronously reads the ACP elicit reply
        // and flushes its log file, so poll briefly under heavy test load.
        timeout(Duration::from_secs(10), async {
            loop {
                let rows = self.lines(name);
                if rows.len() >= expected {
                    return rows;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {expected} line(s) in {name}"))
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Value {
    timeout(Duration::from_secs(30), client.call(method, params))
        .await
        .expect("the call returns")
        .unwrap_or_else(|error| panic!("{method} failed: {error}"))
}

async fn try_rpc(client: &RpcClient, method: &str, params: Value) -> Result<Value, String> {
    timeout(Duration::from_secs(30), client.call(method, params))
        .await
        .map_err(|_| format!("{method} client wait timed out"))?
        .map_err(|error| error.to_string())
}

fn mcp_entry(inventory: &Value) -> &Value {
    inventory["sections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|section| section["kind"] == "mcp_servers")
        .unwrap()["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == "probe")
        .unwrap()
}

struct Shown {
    apply: Value,
    card: Value,
    id: RpcId,
}

/// Starts the sign-in and returns the card agentd asked the person to see.
async fn shown(client: &RpcClient, inbox: &mut RpcInbox, params: Value) -> Shown {
    let call = client.call("agent.extension.apply", params);
    tokio::pin!(call);
    let mut apply = None;
    let mut request = None;
    timeout(Duration::from_secs(30), async {
        loop {
            tokio::select! {
                result = &mut call, if apply.is_none() => {
                    apply = Some(result.unwrap_or_else(|error| panic!("apply failed: {error}")));
                }
                message = inbox.recv() => {
                    if let RpcInbound::Request(request_in) = message.expect("agentd stays connected")
                        && request_in.method == "input.request"
                    {
                        request = Some(request_in);
                    }
                }
            }
            if apply.is_some() && request.is_some() {
                break;
            }
        }
    })
    .await
    .expect("the sign-in card arrives");
    let request = request.unwrap();
    Shown {
        apply: apply.unwrap(),
        card: request.params,
        id: request.id,
    }
}

async fn answer(harness: &Harness, id: RpcId, action: &str) {
    harness
        .client
        .respond_success(id, json!({"action": action, "values": {}}))
        .await
        .unwrap();
}

async fn sign_in_ended(harness: &mut Harness) -> Value {
    timeout(Duration::from_secs(20), async {
        loop {
            match harness.inbox.recv().await.expect("agentd stays connected") {
                RpcInbound::Notification(note) if note.method == "agent.extension.signIn" => {
                    return note.params;
                }
                _ => {}
            }
        }
    })
    .await
    .expect("the sign-in ends without waiting out the browser")
}

#[tokio::test]
async fn an_mcp_elicit_shows_the_address_and_does_not_open_it() {
    let mut harness = Harness::new().await;
    harness.drain();
    let listed = rpc(
        &harness.client,
        "agent.extensions",
        json!({"agent": "grok", "workspacePath": harness.workspace}),
    )
    .await;
    let entry = mcp_entry(&listed);
    assert_eq!(
        entry["management"]["actions"],
        json!(["sign_in", "disable", "remove"])
    );
    let reference = entry["management"]["reference"].clone();
    let refused = try_rpc(
        &harness.client,
        "agent.extension.apply",
        json!({
            "agent": "grok",
            "workspacePath": harness.workspace,
            "kind": "mcp_servers",
            "action": "sign_in",
            "reference": reference,
        }),
    )
    .await
    .unwrap_err();
    assert!(
        refused.contains("Open the Grok Build conversation that uses this server, then sign in."),
        "{refused}"
    );
    assert_eq!(harness.hits.load(Ordering::SeqCst), 0);

    harness.drain();
    let created = rpc(
        &harness.client,
        "session.create",
        json!({"workspacePath": harness.workspace, "agent": "grok"}),
    )
    .await;
    let session = created["snapshot"]["sessionId"].clone();
    harness.drain();
    let listed = rpc(
        &harness.client,
        "agent.extensions",
        json!({
            "agent": "grok",
            "workspacePath": harness.workspace,
            "sessionId": session,
        }),
    )
    .await;
    let reference = mcp_entry(&listed)["management"]["reference"].clone();
    harness.drain();

    let first = shown(
        &harness.client,
        &mut harness.inbox,
        json!({
            "agent": "grok",
            "workspacePath": harness.workspace,
            "sessionId": session,
            "kind": "mcp_servers",
            "action": "sign_in",
            "reference": reference,
        }),
    )
    .await;
    assert_eq!(first.apply["status"], "accepted");
    assert!(first.apply.get("authorizationUrl").is_none());
    assert_eq!(first.card["askedBy"], "probe");
    assert_eq!(first.card["url"], harness.url);
    assert_eq!(first.card["fields"], json!([]));
    assert!(
        first.card["title"].as_str().unwrap().contains("probe"),
        "{}",
        first.card["title"]
    );
    assert_eq!(harness.hits.load(Ordering::SeqCst), 0);
    answer(&harness, first.id, "decline").await;
    let ended = sign_in_ended(&mut harness).await;
    assert_eq!(ended["success"], false);
    assert_eq!(ended["name"], "probe");
    assert_eq!(
        harness
            .wait_lines("grok-elicit.jsonl", 1)
            .await
            .last()
            .unwrap()["action"],
        "decline"
    );
    assert_eq!(harness.hits.load(Ordering::SeqCst), 0);

    harness.drain();
    let listed = rpc(
        &harness.client,
        "agent.extensions",
        json!({
            "agent": "grok",
            "workspacePath": harness.workspace,
            "sessionId": session,
        }),
    )
    .await;
    let reference = mcp_entry(&listed)["management"]["reference"].clone();
    harness.drain();
    let second = shown(
        &harness.client,
        &mut harness.inbox,
        json!({
            "agent": "grok",
            "workspacePath": harness.workspace,
            "sessionId": session,
            "kind": "mcp_servers",
            "action": "sign_in",
            "reference": reference,
        }),
    )
    .await;
    assert!(second.apply.get("authorizationUrl").is_none());
    assert_eq!(second.card["url"], harness.url);
    answer(&harness, second.id, "accept").await;
    let ended = sign_in_ended(&mut harness).await;
    assert_eq!(ended["success"], true);
    assert_eq!(ended["name"], "probe");
    let auth = harness.wait_lines("grok-auth.jsonl", 2).await;
    assert!(
        auth.iter().all(
            |row| row["server_name"] == "probe" && row["session_id"] == "grok-controls-session"
        ),
        "{auth:?}"
    );
    assert_eq!(auth.len(), 2);
    assert_eq!(
        harness
            .wait_lines("grok-elicit.jsonl", 2)
            .await
            .last()
            .unwrap()["action"],
        "accept"
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(harness.hits.load(Ordering::SeqCst), 0);
}
