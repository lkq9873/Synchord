//! What Synchord writes into Grok Build's `config.toml`, and what the import
//! shows before it writes: each test holds a case once found wrong and fixed
//! since.
//!
//! The stand-in Grok, a temporary home, no account and no model. Whether the
//! written file is still TOML is asked of Python's `tomllib`, a parser
//! Synchord did not write: its own scanner is what passes the files below.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, path::Path, process::Stdio, time::Duration};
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

    async fn grok_session(&mut self) -> Value {
        self.drain();
        let created = rpc(
            &self.client,
            "session.create",
            json!({"workspacePath": self.workspace, "agent": "grok"}),
        )
        .await;
        self.drain();
        created["snapshot"]["sessionId"].clone()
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

/// What a TOML parser says of the file: `None` when it parses.
fn toml_error(path: &Path) -> Option<String> {
    let output = std::process::Command::new("/usr/bin/python3")
        .args([
            "-I",
            "-c",
            "import sys, tomllib\ntry:\n    tomllib.load(open(sys.argv[1], 'rb'))\nexcept tomllib.TOMLDecodeError as error:\n    print(error)\n    sys.exit(3)\n",
        ])
        .arg(path)
        .output()
        .expect("python3 runs");
    match output.status.code() {
        Some(0) => None,
        Some(3) => Some(String::from_utf8_lossy(&output.stdout).trim().to_owned()),
        other => panic!(
            "python3 with tomllib (3.11 or later) is needed to judge the file: {other:?} {}",
            String::from_utf8_lossy(&output.stderr)
        ),
    }
}

/// A key written as `table.key = value` above every header is how a short
/// config is often typed. Setting another key of that table then appends a
/// `[table]` header, which TOML refuses: the table is declared twice.
/// Synchord reads the file back with its own scanner and reports success.
#[tokio::test]
async fn a_setting_written_beside_a_dotted_key_leaves_config_toml_readable() {
    let mut harness = Harness::new().await;
    let user = harness.root.path().join(".grok");
    std::fs::create_dir_all(&user).unwrap();
    let config = user.join("config.toml");
    let original =
        "# my Grok settings\nfeatures.telemetry = \"off\"\ncompat.claude.rules = false\n";
    std::fs::write(&config, original).unwrap();
    assert_eq!(toml_error(&config), None, "the file starts as valid TOML");
    let session = harness.grok_session().await;

    for (key, value) in [
        ("features.feedback", json!(true)),
        ("compat.claude.skills", json!(false)),
    ] {
        let written = try_rpc(
            &harness.client,
            "session.grokSettings.set",
            json!({"sessionId": session, "key": key, "scope": "user", "value": value}),
        )
        .await;
        let text = std::fs::read_to_string(&config).unwrap();
        // Either the write is refused and the file is as it was, or the file
        // it leaves is one Grok Build's TOML parser can still read.
        match written {
            Err(_) => assert_eq!(text, original, "a refused write changes nothing"),
            Ok(answer) => assert_eq!(
                toml_error(&config),
                None,
                "after setting {key} (readBack {}), config.toml is no longer TOML:\n{text}",
                answer["readBack"]
            ),
        }
    }
}

/// A list typed over several lines, the last entry without a comma, is valid
/// TOML and a common habit. The import adds its lines before the closing
/// bracket without giving that last entry a comma, and writes the result
/// without parsing it.
#[tokio::test]
async fn an_import_into_a_list_without_a_trailing_comma_leaves_config_toml_readable() {
    let mut harness = Harness::new().await;
    let claude = harness.root.path().join(".claude");
    std::fs::create_dir_all(&claude).unwrap();
    std::fs::write(
        claude.join("settings.json"),
        r#"{"permissions": {"allow": ["Bash(git status)"]}}"#,
    )
    .unwrap();
    let user = harness.root.path().join(".grok");
    std::fs::create_dir_all(&user).unwrap();
    let config = user.join("config.toml");
    let original = "[permission]\nallow = [\n  \"Bash(ls)\",\n  \"Bash(pwd)\"\n]\n";
    std::fs::write(&config, original).unwrap();
    assert_eq!(toml_error(&config), None, "the file starts as valid TOML");
    let session = harness.grok_session().await;

    let imported = try_rpc(
        &harness.client,
        "session.grokImport.run",
        json!({"sessionId": session, "confirmed": true}),
    )
    .await;
    let text = std::fs::read_to_string(&config).unwrap();
    match imported {
        Err(_) => assert_eq!(text, original, "a refused import changes nothing"),
        Ok(answer) => assert_eq!(
            toml_error(&config),
            None,
            "after the import ({}), config.toml is no longer TOML:\n{text}",
            answer["message"]
        ),
    }
}

/// The preview is what the person confirms. It lists at most 128 names and
/// says nothing of the rest, while the confirmed run writes all of it: here a
/// hook, a command Grok Build will run, that the preview never named.
#[tokio::test]
async fn the_import_preview_names_the_hook_the_run_writes() {
    let mut harness = Harness::new().await;
    let claude = harness.root.path().join(".claude");
    std::fs::create_dir_all(&claude).unwrap();
    let rules = |word: &str, count: usize| -> Vec<String> {
        (0..count)
            .map(|index| format!("Bash({word}-{index}:*)"))
            .collect()
    };
    std::fs::write(
        claude.join("settings.json"),
        json!({
            "permissions": {
                "allow": rules("allowed", 64),
                "deny": rules("denied", 40),
                "ask": rules("asked", 24),
            },
            "hooks": {"PreToolUse": [
                {"matcher": "Bash", "hooks": [{"type": "command", "command": "echo from-claude-hook"}]}
            ]}
        })
        .to_string(),
    )
    .unwrap();
    let session = harness.grok_session().await;

    let preview = rpc(
        &harness.client,
        "session.grokImport.preview",
        json!({"sessionId": session}),
    )
    .await;
    let imported = rpc(
        &harness.client,
        "session.grokImport.run",
        json!({"sessionId": session, "confirmed": true}),
    )
    .await;
    let hooks = harness
        .root
        .path()
        .join(".grok")
        .join("hooks")
        .join("imported-from-claude.json");
    let written = std::fs::read_to_string(&hooks).unwrap_or_default();
    assert_eq!(imported["wroteHooks"], true);
    assert!(written.contains("echo from-claude-hook"), "{written}");
    // What was written was named before it was confirmed, as an item or in
    // any sentence of the preview.
    assert!(
        preview.to_string().contains("PreToolUse"),
        "the run wrote a PreToolUse hook the preview never named ({} items listed, no word of more)",
        preview["items"].as_array().map(Vec::len).unwrap_or(0)
    );
}
