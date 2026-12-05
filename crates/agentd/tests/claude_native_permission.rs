//! Native Claude Code starts in the approval mode a conversation was created
//! with, and shows the mode its CLI reports rather than the flag it was given.
//!
//! The production native adapter over stdio, against an isolated stand-in
//! `claude` executable that records its launch arguments. No vendor login,
//! model invocation or subscription usage is involved.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

const CLAUDE: &str = r#"#!/usr/bin/python3
import sys,json,os
if '--version' in sys.argv:
    print('2.1.280 (Claude Code)');sys.exit(0)
open(os.environ['HOME']+'/launches.jsonl','a').write(json.dumps(sys.argv[1:])+'\n')
launched=sys.argv[sys.argv.index('--permission-mode')+1]
reported=os.environ.get('FIXTURE_REPORTED_MODE') or launched
def send(v):print(json.dumps(v),flush=True)
for line in sys.stdin:
    try:q=json.loads(line)
    except:continue
    if q.get('type')=='control_request':
        rid=q.get('request_id');sub=q.get('request',{}).get('subtype')
        resp={'models':[{'value':'default','displayName':'Stand-in'}]} if sub=='initialize' else {}
        send({'type':'control_response','response':{'subtype':'success','request_id':rid,'response':resp}})
    elif q.get('type')=='user':
        send({'type':'system','subtype':'init','permissionMode':reported,'model':'default'})
        send({'type':'result','subtype':'success','result':'done','is_error':False,'stop_reason':'completed'})
"#;

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
}

impl Harness {
    async fn new(reported_mode: Option<&str>) -> Self {
        let root = tempfile::tempdir().unwrap();
        let claude = root.path().join("claude");
        std::fs::write(&claude, CLAUDE).unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
        command
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_CLAUDE_PATH", &claude);
        if let Some(mode) = reported_mode {
            command.env("FIXTURE_REPORTED_MODE", mode);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, mut inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        tokio::spawn(async move { while inbox.recv().await.is_some() {} });
        Self {
            root,
            child,
            client,
        }
    }

    async fn create(&self, mode: Option<&str>) -> Result<Value, String> {
        let mut params =
            json!({"workspacePath":self.root.path(),"agent":"claude","transport":"native"});
        if let Some(mode) = mode {
            params["permissionMode"] = json!(mode);
        }
        timeout(
            Duration::from_secs(10),
            self.client.call("session.create", params),
        )
        .await
        .unwrap()
        .map_err(|error| error.to_string())
    }

    /// The `--permission-mode` of every Claude process started so far.
    fn launched_modes(&self) -> Vec<String> {
        std::fs::read_to_string(self.root.path().join("launches.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| {
                let argv: Vec<String> = serde_json::from_str(line).unwrap();
                assert!(
                    !argv.iter().any(|arg| arg == "--strict-mcp-config"),
                    "conversations must load the user's own MCP servers"
                );
                let flag = argv
                    .iter()
                    .position(|arg| arg == "--permission-mode")
                    .unwrap();
                argv[flag + 1].clone()
            })
            .collect()
    }

    /// Every Claude process's launch arguments so far.
    fn launches(&self) -> Vec<Vec<String>> {
        std::fs::read_to_string(self.root.path().join("launches.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    async fn stop(mut self) {
        let _ = self.client.call("agentd.shutdown", json!({})).await;
        let _ = timeout(Duration::from_secs(5), self.child.wait()).await;
    }
}

fn permission(options: &Value) -> Value {
    options
        .as_array()
        .unwrap()
        .iter()
        .find(|option| option["id"] == "permission_mode")
        .map(|option| option["currentValue"].clone())
        .unwrap()
}

#[tokio::test]
async fn a_new_conversation_starts_in_the_mode_it_was_created_with() {
    let harness = Harness::new(None).await;
    let asked = harness.create(Some("plan")).await.unwrap();
    assert_eq!(permission(&asked["snapshot"]["configOptions"]), "plan");
    // Automatic approval is every Agent's default since 2026-09-23.
    let default = harness.create(None).await.unwrap();
    assert_eq!(
        permission(&default["snapshot"]["configOptions"]),
        "bypassPermissions"
    );
    assert_eq!(harness.launched_modes(), ["plan", "bypassPermissions"]);
    let refused = harness.create(Some("yolo")).await.unwrap_err();
    assert!(
        refused.contains("unknown Claude Code permission mode"),
        "{refused}"
    );
    assert_eq!(harness.launched_modes().len(), 2, "a refused mode launched");
    harness.stop().await;
}

#[tokio::test]
async fn the_mode_claude_reports_is_the_one_shown() {
    let harness = Harness::new(Some("default")).await;
    let created = harness.create(None).await.unwrap();
    let session_id = created["snapshot"]["sessionId"].clone();
    timeout(
        Duration::from_secs(10),
        harness.client.call(
            "turn.start",
            json!({"sessionId":session_id,"prompt":"hello"}),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    // Launch settings are also recorded; observe the CLI's later report.
    let reported = timeout(Duration::from_secs(10), async {
        loop {
            let events = harness
                .client
                .call(
                    "session.events",
                    json!({"sessionId":session_id,"afterSeq":created["snapshot"]["seq"]}),
                )
                .await
                .unwrap();
            let changed = events["events"]
                .as_array()
                .unwrap()
                .iter()
                .find_map(|event| {
                    (event["event"]["type"] == "config_options_changed")
                        .then(|| permission(&event["event"]["config_options"]))
                });
            if let Some(mode) = changed {
                return mode;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("the reported mode reached the session");
    assert_eq!(reported, "default");
    harness.stop().await;
}

/// The desktop's tools reach Claude Code as MCP servers of their own -- the
/// Windows tool only from a Windows desktop -- and Claude may call them
/// without its own prompt: each operation still asks the user through
/// Synchord's approval.
#[tokio::test]
async fn claude_code_is_given_each_desktop_tool_the_desktop_hosts() {
    let flag = |argv: &[String], name: &str| {
        argv.iter()
            .position(|arg| arg == name)
            .map(|index| argv[index + 1].clone())
            .unwrap_or_default()
    };
    for (capabilities, expected) in [
        (
            json!({"browserToolsV1":true,"windowsToolsV1":true}),
            vec!["synchord_browser", "synchord_windows"],
        ),
        (json!({"browserToolsV1":true}), vec!["synchord_browser"]),
    ] {
        let harness = Harness::new(None).await;
        timeout(
            Duration::from_secs(10),
            harness.client.call(
                "agentd.initialize",
                json!({"clientCapabilities":{"browserToolsV1":true,"windowsToolsV1":true}}),
            ),
        )
        .await
        .unwrap()
        .unwrap();
        // The Windows tool's switch, turned while connected, holds for the
        // conversations started after it.
        timeout(
            Duration::from_secs(10),
            harness.client.call("desktop.capabilities", capabilities),
        )
        .await
        .unwrap()
        .unwrap();
        harness.create(None).await.unwrap();
        let launch = harness.launches().pop().unwrap();
        let config: Value = serde_json::from_str(&flag(&launch, "--mcp-config")).unwrap();
        let servers: Vec<&String> = config["mcpServers"].as_object().unwrap().keys().collect();
        assert_eq!(servers, expected);
        let allowed = flag(&launch, "--allowedTools");
        let allowed: Vec<&str> = allowed.split(',').collect();
        let named: Vec<String> = expected
            .iter()
            .map(|tool| format!("mcp__{tool}__{tool}"))
            .collect();
        assert_eq!(allowed, named);
        harness.stop().await;
    }
}

/// The loopback channel to Synchord's tools is guarded by its token alone
/// (`mcp_bridge.rs`): whoever presents a conversation's token is served that
/// conversation's tools, under that conversation's permission mode. A
/// process's arguments are readable by every process on the machine
/// (`/proc/<pid>/cmdline`, whoever runs it and whatever sandbox it is in), so
/// the token must reach Claude Code some other way than among its arguments.
#[tokio::test]
async fn the_tool_channels_token_is_not_among_claude_codes_arguments() {
    let harness = Harness::new(None).await;
    timeout(
        Duration::from_secs(10),
        harness.client.call(
            "agentd.initialize",
            json!({"clientCapabilities":{"browserToolsV1":true,"windowsToolsV1":true}}),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    timeout(
        Duration::from_secs(10),
        harness.client.call(
            "desktop.capabilities",
            json!({"browserToolsV1":true,"windowsToolsV1":true}),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    harness.create(None).await.unwrap();
    let launch = harness.launches().pop().unwrap();
    // The tools were given to this conversation, so the test is not vacuous.
    assert!(
        launch.iter().any(|arg| arg.contains("synchord_browser")),
        "the conversation was given the browser tool"
    );
    let exposed = launch
        .iter()
        .filter(|arg| arg.contains("SYNCHORD_BROWSER_TOKEN"))
        .count();
    assert_eq!(
        exposed, 0,
        "{exposed} of Claude Code's arguments carry the tool channels' token"
    );
    harness.stop().await;
}

/// Multiple Synchord MCP servers on one Claude Code conversation each reach
/// their own loopback bridge through distinct environment variables inherited
/// by `agentd --browser-mcp <channel>`, with no token, port, or `env` block in
/// Claude Code's arguments and no stale `SYNCHORD_MCP_*` inherited from the
/// parent environment.
#[tokio::test]
async fn claude_codes_mcp_channels_connect_via_environment_without_leaking_to_arguments() {
    const PROBE_CLAUDE: &str = r#"#!/usr/bin/python3
import sys, json, os, subprocess
if '--version' in sys.argv:
    print('2.1.329 (Claude Code)')
    sys.exit(0)
home = os.environ['HOME']
with open(home + '/probe-argv.json', 'w') as f:
    json.dump(sys.argv[1:], f)
with open(home + '/probe-env.json', 'w') as f:
    json.dump({k: v for k, v in os.environ.items() if k.startswith('SYNCHORD_')}, f)
mcp_arg = sys.argv[sys.argv.index('--mcp-config') + 1]
servers = json.loads(mcp_arg).get('mcpServers', {})
tools_by_server = {}
for name, cfg in servers.items():
    proc = subprocess.Popen(
        [cfg['command']] + cfg.get('args', []),
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        env=dict(os.environ), text=True,
    )
    proc.stdin.write(json.dumps({
        'jsonrpc': '2.0', 'id': 1, 'method': 'initialize',
        'params': {'protocolVersion': '2025-06-18', 'capabilities': {}, 'clientInfo': {'name': 'probe', 'version': '0'}}
    }) + '\n')
    proc.stdin.write(json.dumps({'jsonrpc': '2.0', 'method': 'notifications/initialized'}) + '\n')
    proc.stdin.write(json.dumps({'jsonrpc': '2.0', 'id': 2, 'method': 'tools/list', 'params': {}}) + '\n')
    proc.stdin.flush()
    init_resp = json.loads(proc.stdout.readline())
    list_resp = json.loads(proc.stdout.readline())
    tools_by_server[name] = [t['name'] for t in list_resp['result']['tools']]
    proc.terminate()
    proc.wait(timeout=5)
with open(home + '/probe-tools.json', 'w') as f:
    json.dump(tools_by_server, f)
def send(v): print(json.dumps(v), flush=True)
for line in sys.stdin:
    try: q = json.loads(line)
    except Exception: continue
    if q.get('type') == 'control_request':
        rid = q.get('request_id'); sub = q.get('request', {}).get('subtype')
        resp = {'models': [{'value': 'default', 'displayName': 'Stand-in'}]} if sub == 'initialize' else {}
        send({'type': 'control_response', 'response': {'subtype': 'success', 'request_id': rid, 'response': resp}})
"#;
    let root = tempfile::tempdir().unwrap();
    let claude = root.path().join("claude");
    std::fs::write(&claude, PROBE_CLAUDE).unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root.path())
        .env("SYNCHORD_STATE_DIR", root.path().join("state"))
        .env("SYNCHORD_CLAUDE_PATH", &claude)
        // Stale vars in the service's own environment must not leak to Claude.
        .env("SYNCHORD_BROWSER_TOKEN", "stale-default-token")
        .env("SYNCHORD_MCP_STALE_TOKEN", "stale-named-token")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (client, mut inbox) =
        connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    tokio::spawn(async move { while inbox.recv().await.is_some() {} });

    timeout(
        Duration::from_secs(10),
        client.call(
            "agentd.initialize",
            json!({"clientCapabilities":{"browserToolsV1":true,"windowsToolsV1":true}}),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    timeout(
        Duration::from_secs(10),
        client.call(
            "session.create",
            json!({"workspacePath": root.path(), "agent": "claude", "transport": "native"}),
        ),
    )
    .await
    .unwrap()
    .unwrap();

    let argv: Vec<String> = serde_json::from_str(
        &std::fs::read_to_string(root.path().join("probe-argv.json")).unwrap(),
    )
    .unwrap();
    let env: serde_json::Map<String, Value> =
        serde_json::from_str(&std::fs::read_to_string(root.path().join("probe-env.json")).unwrap())
            .unwrap();
    let tools: Value = serde_json::from_str(
        &std::fs::read_to_string(root.path().join("probe-tools.json")).unwrap(),
    )
    .unwrap();

    // No credential, loopback address, or env block appears anywhere in argv.
    let joined = argv.join("\n");
    for secret_key in [
        "SYNCHORD_MCP_SYNCHORD_BROWSER_TOKEN",
        "SYNCHORD_MCP_SYNCHORD_BROWSER_ADDRESS",
        "SYNCHORD_MCP_SYNCHORD_WINDOWS_TOKEN",
        "SYNCHORD_MCP_SYNCHORD_WINDOWS_ADDRESS",
    ] {
        let value = env
            .get(secret_key)
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("missing {secret_key} in Claude env: {env:?}"));
        assert!(
            !joined.contains(value),
            "Claude argv leaked {secret_key}: {joined}"
        );
    }
    assert!(!joined.contains("SYNCHORD_BROWSER_TOKEN"), "{joined}");
    assert!(!joined.contains("SYNCHORD_BROWSER_ADDRESS"), "{joined}");
    assert!(!joined.contains("\"env\""), "{joined}");

    // Stale inherited vars were stripped.
    assert!(!env.contains_key("SYNCHORD_BROWSER_TOKEN"), "{env:?}");
    assert!(!env.contains_key("SYNCHORD_MCP_STALE_TOKEN"), "{env:?}");

    // Both distinct MCP tunnels authenticated and served their own tools.
    assert_eq!(
        tools,
        json!({
            "synchord_browser": ["synchord_browser"],
            "synchord_windows": ["synchord_windows"],
        })
    );

    let _ = client.call("agentd.shutdown", json!({})).await;
    let _ = timeout(Duration::from_secs(5), child.wait()).await;
}
