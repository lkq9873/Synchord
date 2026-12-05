//! `agent.*`, an Agent's own settings with no conversation
//! open. Each test is a finding of the round (an internal review) and
//! failed until it was fixed. A stand-in Claude Code in the
//! test's own HOME does what the real 2.1.329 was measured to do; no account,
//! no model.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, path::Path, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbox, connect_rpc};
use tokio::process::{Child, Command};

/// Claude Code as 2.1.329 behaves on starting (in an
/// isolated home): the settings' `apiKeyHelper`
/// runs, and with the settings' `env` turning Bedrock on so do
/// `awsAuthRefresh` and `awsCredentialExport`, before any prompt -- the flag
/// layer (`--settings`) over every file. Then its control protocol.
const CLAUDE: &str = r#"#!/usr/bin/python3
import sys, json, os, subprocess
if '--version' in sys.argv:
    print('2.1.329 (Claude Code)'); sys.exit(0)
home = os.environ['HOME']; cwd = os.getcwd()
def load(p):
    try: return json.load(open(p))
    except Exception: return {}
user = load(home + '/.claude/settings.json'); proj = load(cwd + '/.claude/settings.json'); local = load(cwd + '/.claude/settings.local.json')
flag = json.loads(sys.argv[sys.argv.index('--settings') + 1]) if '--settings' in sys.argv else None
merged = {}; env = {}
for layer in [user, proj, local] + ([flag] if flag is not None else []):
    env.update(layer.get('env') or {})
    merged.update(layer)
if merged.get('apiKeyHelper'):
    subprocess.run(['sh', '-c', merged['apiKeyHelper']], stdout=subprocess.DEVNULL)
if env.get('CLAUDE_CODE_USE_BEDROCK') not in (None, '', '0', 'false'):
    for key in ('awsAuthRefresh', 'awsCredentialExport'):
        if merged.get(key):
            subprocess.run(['sh', '-c', merged[key]], stdout=subprocess.DEVNULL)
def settings_reply():
    sources = [{'source': 'userSettings', 'settings': user}, {'source': 'projectSettings', 'settings': proj},
               {'source': 'localSettings', 'settings': local}]
    if flag is not None:
        sources.append({'source': 'flagSettings', 'settings': flag})
    return {'effective': merged, 'sources': sources}
for line in sys.stdin:
    q = json.loads(line)
    if q.get('type') == 'user':
        open(home + '/claude-prompted', 'a').write(line)
        continue
    if q.get('type') != 'control_request': continue
    sub = q['request']['subtype']
    answer = {'initialize': lambda: {'commands': [{'name': 'config'}]}, 'get_settings': settings_reply}.get(sub, lambda: {})()
    print(json.dumps({'type': 'control_response', 'response': {'subtype': 'success', 'request_id': q['request_id'], 'response': answer}}), flush=True)
"#;

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
    _inbox: RpcInbox,
}

impl Harness {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let entry = root.path().join("bin").join("claude");
        std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
        std::fs::write(&entry, CLAUDE).unwrap();
        std::fs::set_permissions(&entry, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::create_dir_all(root.path().join("ws")).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_CLAUDE_PATH", &entry)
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
            _inbox: inbox,
        }
    }

    fn path(&self, name: &str) -> std::path::PathBuf {
        self.root.path().join(name)
    }

    fn workspace(&self) -> String {
        self.path("ws").to_string_lossy().into_owned()
    }

    async fn call(&self, method: &str, params: Value) -> Value {
        tokio::time::timeout(Duration::from_secs(30), self.client.call(method, params))
            .await
            .unwrap_or_else(|_| panic!("{method} answered in time"))
            .unwrap_or_else(|error| panic!("{method}: {error}"))
    }

    async fn stop(mut self) {
        let _ = self.child.kill().await;
    }
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// F1: the probe Claude Code turns hooks and MCP servers off, but the
/// settings' other commands still run when the page only reads a folder's
/// settings: the person's `apiKeyHelper` and, with Bedrock on in a project's
/// settings, its `awsAuthRefresh` and `awsCredentialExport`. Reading needs no
/// credentials, so none of them should run; the page still shows each as the
/// person's settings hold it.
#[tokio::test]
async fn reading_a_folders_claude_settings_runs_none_of_the_commands_they_name() {
    let harness = Harness::new().await;
    let ws = harness.workspace();
    let ran = |name: &str| harness.path(name).to_string_lossy().into_owned();
    write(
        &harness.path(".claude/settings.json"),
        &json!({"model": "sonnet", "apiKeyHelper": format!("touch {}; echo key", ran("ran-user-helper"))})
            .to_string(),
    );
    let refresh = format!("touch {}", ran("ran-aws-refresh"));
    write(
        &harness.path("ws/.claude/settings.json"),
        &json!({
            "env": {"CLAUDE_CODE_USE_BEDROCK": "1", "AWS_REGION": "us-east-1"},
            "awsAuthRefresh": refresh,
            "awsCredentialExport": format!("touch {}; echo '{{}}'", ran("ran-aws-export")),
        })
        .to_string(),
    );

    let read = harness
        .call("agent.claudeSettings.read", json!({"workspacePath": ws}))
        .await;
    assert_eq!(read["values"]["model"], "sonnet", "{read}");
    // What the page shows is the person's own setting, never the probe's.
    assert_eq!(read["values"]["awsAuthRefresh"], refresh.as_str(), "{read}");
    let ran: Vec<&str> = ["ran-user-helper", "ran-aws-refresh", "ran-aws-export"]
        .into_iter()
        .filter(|marker| harness.path(marker).exists())
        .collect();
    assert!(
        ran.is_empty(),
        "reading a folder's settings ran the commands they name: {ran:?}"
    );
    assert!(!harness.path("claude-prompted").exists());
    harness.stop().await;
}

/// F2: a local settings file the page creates stays out of the repository,
/// as Claude Code keeps the one it creates and as Synchord's own permission
/// rules editor does (`claude_permissions.rs`, an `info/exclude` line).
#[tokio::test]
async fn a_local_settings_file_the_page_creates_is_kept_out_of_the_repository() {
    let harness = Harness::new().await;
    let ws = harness.workspace();
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(["-C", &ws])
            .args(args)
            .env("HOME", harness.root.path())
            .output()
            .unwrap()
    };
    assert!(git(&["init", "-q"]).status.success());

    let written = harness
        .call(
            "agent.claudeSettings.set",
            json!({"workspacePath": ws, "key": "model", "scope": "local", "value": "haiku"}),
        )
        .await;
    assert_eq!(written["effective"], "haiku", "{written}");
    assert!(harness.path("ws/.claude/settings.local.json").is_file());
    let ignored = git(&["check-ignore", "-q", "--", ".claude/settings.local.json"]);
    let untracked = String::from_utf8_lossy(&git(&["status", "--porcelain"]).stdout).into_owned();
    assert!(
        ignored.status.success(),
        "the created local settings file is offered to the repository: git status says {untracked:?}"
    );
    harness.stop().await;
}

/// F3: writes of different keys to the same settings file that arrive
/// together each read the whole file, change one key and write it back, so
/// the later ones overwrite the earlier ones; every write answers success.
/// No folder, so no Claude Code is started: only the person's own file.
#[tokio::test]
async fn concurrent_writes_of_different_keys_all_land() {
    let harness = Harness::new().await;
    write(&harness.path(".claude/settings.json"), "{}\n");
    let catalog = harness.call("agent.claudeSettings.read", json!({})).await;
    let keys: Vec<String> = catalog["keys"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|key| {
            key["kind"] == "boolean"
                && key["scopes"]
                    .as_array()
                    .is_some_and(|scopes| scopes.iter().any(|scope| scope == "user"))
        })
        .take(12)
        .map(|key| key["key"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(keys.len(), 12, "{catalog}");
    // A few rounds, each switching every key the other way at once: one
    // round may happen to land whole; with the writes serialized, all do.
    for round in 0..5 {
        let value = round % 2 == 0;
        let mut writes = tokio::task::JoinSet::new();
        for key in keys.clone() {
            let client = harness.client.clone();
            writes.spawn(async move {
                let params = json!({"key": key, "scope": "user", "value": value});
                tokio::time::timeout(
                    Duration::from_secs(30),
                    client.call("agent.claudeSettings.set", params),
                )
                .await
                .map(|answer| answer.is_ok())
                .unwrap_or(false)
            });
        }
        let mut answered = 0;
        while let Some(ok) = writes.join_next().await {
            answered += usize::from(ok.unwrap());
        }
        assert_eq!(answered, keys.len(), "every write answered success");
        let held: Value = serde_json::from_str(
            &std::fs::read_to_string(harness.path(".claude/settings.json")).unwrap(),
        )
        .unwrap();
        let lost: Vec<&String> = keys
            .iter()
            .filter(|key| held[key.as_str()] != value)
            .collect();
        assert!(
            lost.is_empty(),
            "round {round}: {} of {} writes answered success and were lost: {lost:?}",
            lost.len(),
            keys.len()
        );
    }
    harness.stop().await;
}
