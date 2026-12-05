//! Grok Build's doctor page and Claude import against the local stand-in.
//! The import writes only this test's temporary home. No credentials, model
//! or live Grok are used.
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
    timeout(Duration::from_secs(40), client.call(method, params))
        .await
        .expect("the call returns")
        .unwrap_or_else(|error| panic!("{method} failed: {error}"))
}

async fn try_rpc(client: &RpcClient, method: &str, params: Value) -> Result<Value, String> {
    timeout(Duration::from_secs(40), client.call(method, params))
        .await
        .map_err(|_| format!("{method} client wait timed out"))?
        .map_err(|error| error.to_string())
}

fn maint_log(root: &std::path::Path) -> String {
    std::fs::read_to_string(root.join("grok-maint.jsonl")).unwrap_or_default()
}

#[tokio::test]
async fn doctor_is_read_only_until_confirmed_and_claude_import_copies_names() {
    let mut harness = Harness::new().await;
    harness.drain();
    let created = rpc(
        &harness.client,
        "session.create",
        json!({"workspacePath": harness.workspace, "agent": "grok"}),
    )
    .await;
    let session = created["snapshot"]["sessionId"].clone();
    let commands = created["snapshot"]["commands"].as_array().unwrap();
    assert_eq!(
        commands
            .iter()
            .find(|command| command["name"] == "doctor")
            .unwrap()["action"]["type"],
        "manage_grok_maintenance"
    );
    assert_eq!(
        commands
            .iter()
            .find(|command| command["name"] == "import-claude")
            .unwrap()["action"]["type"],
        "import_grok_claude"
    );

    harness.drain();
    let page = rpc(
        &harness.client,
        "session.grokMaintenance.read",
        json!({"sessionId": session}),
    )
    .await;
    let page_text = page.to_string();
    for secret in [
        "SECRET-INSTRUCTIONS",
        "SECRET-RULE",
        "SECRET-SKILL",
        "SECRET-HEADER",
        "SECRET-BODY",
        "SECRET-CELL",
        "SECRET-CONFLICT",
        "SHOULD-NOT-LEAK",
        "fixture-fix",
    ] {
        assert!(!page_text.contains(secret), "{secret} leaked: {page_text}");
    }
    assert_eq!(page["findings"][0]["id"], "clipboard.delivery-unavailable");
    assert_eq!(page["findings"][0]["automatic"], true);
    assert_eq!(page["findings"][1]["automatic"], false);
    assert_eq!(page["inspect"]["projectTrusted"], true);
    assert_eq!(page["inspect"]["compat"][0]["vendor"], "claude");
    assert_eq!(page["inspect"]["mcpCount"], 1);
    assert_eq!(page["inspect"]["conflicts"][0], "compat.claude.skills");
    assert_eq!(page["disk"]["totalBytes"], 1000);
    assert!(
        page["cleanupOffer"]
            .as_str()
            .unwrap()
            .contains("Dry run: no changes made.")
    );
    assert!(
        maint_log(harness.root.path()).is_empty(),
        "a read must not change anything"
    );

    let refused = try_rpc(
        &harness.client,
        "session.grokMaintenance.apply",
        json!({"sessionId": session, "action": "doctor_fix", "id": "clipboard.delivery-unavailable", "confirmed": false}),
    )
    .await
    .unwrap_err();
    assert!(
        refused.contains("Confirm this before Grok Build changes anything."),
        "{refused}"
    );
    assert!(maint_log(harness.root.path()).is_empty());

    let no_fix = try_rpc(
        &harness.client,
        "session.grokMaintenance.apply",
        json!({"sessionId": session, "action": "doctor_fix", "id": "terminal.limited-color", "confirmed": true}),
    )
    .await
    .unwrap_err();
    assert!(
        no_fix.contains("That finding has no automatic fix."),
        "{no_fix}"
    );
    assert!(maint_log(harness.root.path()).is_empty());

    harness.drain();
    let fixed = rpc(
        &harness.client,
        "session.grokMaintenance.apply",
        json!({"sessionId": session, "action": "doctor_fix", "id": "clipboard.delivery-unavailable", "confirmed": true}),
    )
    .await;
    assert!(
        fixed["output"]
            .as_str()
            .unwrap()
            .contains("fixed clipboard")
    );
    let log = maint_log(harness.root.path());
    assert!(log.contains("doctor-fix"), "{log}");
    assert!(log.contains("--yes"), "{log}");
    assert!(!log.contains("--force"), "{log}");

    harness.drain();
    let cleaned = rpc(
        &harness.client,
        "session.grokMaintenance.apply",
        json!({"sessionId": session, "action": "du_clean_orphaned", "confirmed": true}),
    )
    .await;
    assert!(cleaned["output"].as_str().unwrap().contains("cleaned"));
    let log = maint_log(harness.root.path());
    assert!(log.contains("--clean-orphaned"), "{log}");
    assert!(log.contains("--yes"), "{log}");

    harness.drain();
    let collected = rpc(
        &harness.client,
        "session.grokMaintenance.apply",
        json!({"sessionId": session, "action": "worktree_gc", "confirmed": true}),
    )
    .await;
    assert!(collected["output"].as_str().unwrap().contains("gc ran"));
    let log = maint_log(harness.root.path());
    assert!(log.contains("\"gc\""), "{log}");
    assert!(log.contains("7d"), "{log}");
    assert!(!log.contains("--dry-run"), "{log}");
    assert!(!log.contains("--force"), "{log}");

    let doctor_prompt = try_rpc(
        &harness.client,
        "turn.start",
        json!({"sessionId": session, "prompt": "/doctor"}),
    )
    .await
    .unwrap_err();
    assert!(
        doctor_prompt.contains("session.grokMaintenance"),
        "{doctor_prompt}"
    );
    let import_prompt = try_rpc(
        &harness.client,
        "turn.start",
        json!({"sessionId": session, "prompt": "/import-claude"}),
    )
    .await
    .unwrap_err();
    assert!(
        import_prompt.contains("session.grokImport"),
        "{import_prompt}"
    );

    harness.drain();
    let empty = rpc(
        &harness.client,
        "session.grokImport.preview",
        json!({"sessionId": session}),
    )
    .await;
    assert_eq!(empty["empty"], true);
    assert_eq!(empty["message"], "No Claude settings found to import.");

    let claude = harness.root.path().join(".claude");
    std::fs::create_dir_all(claude.join("rules")).unwrap();
    std::fs::create_dir_all(claude.join("skills").join("demo")).unwrap();
    std::fs::write(claude.join("rules").join("team.md"), "secret rule body\n").unwrap();
    std::fs::write(
        claude.join("skills").join("demo").join("SKILL.md"),
        "secret skill body\n",
    )
    .unwrap();
    std::fs::write(
        claude.join("settings.json"),
        r#"{
            "env": {"FOO": "secret-value"},
            "permissions": {"allow": ["Bash(git *)"]},
            "mcpServers": {"sentry": {"url": "https://mcp.example/mcp", "headers": {"Authorization": "Bearer SECRET"}}},
            "hooks": {"PreToolUse": [
                {"matcher": ["Bash"], "hooks": [{"type": "command", "command": "skipped-matcher"}]},
                {"matcher": "Bash", "hooks": [
                    {"type": "prompt", "prompt": "secret-prompt"},
                    {"type": "command", "command": "echo hi", "timeout": 1.5, "onFailure": "block"}
                ]}
            ]}
        }"#,
    )
    .unwrap();
    let config = harness.root.path().join(".grok").join("config.toml");
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(&config, "# kept\n[features]\nfeedback = false\n").unwrap();

    harness.drain();
    let preview = rpc(
        &harness.client,
        "session.grokImport.preview",
        json!({"sessionId": session}),
    )
    .await;
    let preview_text = preview.to_string();
    assert_eq!(preview["message"], "Found Claude settings to import:");
    assert!(preview_text.contains("FOO"), "{preview_text}");
    assert!(preview_text.contains("sentry"), "{preview_text}");
    assert!(preview_text.contains("team.md"), "{preview_text}");
    assert!(preview_text.contains("extra_rule_dirs"), "{preview_text}");
    assert!(preview_text.contains("extra_skill_dirs"), "{preview_text}");
    assert!(!preview_text.contains("secret-value"), "{preview_text}");
    assert!(!preview_text.contains("Bearer"), "{preview_text}");
    assert!(!preview_text.contains("secret-prompt"), "{preview_text}");
    assert!(!preview_text.contains("secret rule body"), "{preview_text}");

    let held = try_rpc(
        &harness.client,
        "session.grokImport.run",
        json!({"sessionId": session, "confirmed": false}),
    )
    .await
    .unwrap_err();
    assert!(
        held.contains("Confirm this before Grok Build changes anything."),
        "{held}"
    );
    assert_eq!(
        std::fs::read_to_string(&config).unwrap(),
        "# kept\n[features]\nfeedback = false\n"
    );

    harness.drain();
    let imported = rpc(
        &harness.client,
        "session.grokImport.run",
        json!({"sessionId": session, "confirmed": true}),
    )
    .await;
    let imported_text = imported.to_string();
    assert!(!imported_text.contains("secret-value"), "{imported_text}");
    assert!(!imported_text.contains("Bearer"), "{imported_text}");
    assert_eq!(imported["wroteConfig"], true);
    assert_eq!(imported["wroteHooks"], true);
    assert!(
        imported["message"]
            .as_str()
            .unwrap()
            .contains("Wrote imported settings to config.toml")
    );

    let written = std::fs::read_to_string(&config).unwrap();
    assert!(written.contains("# kept"), "{written}");
    assert!(written.contains("feedback = false"), "{written}");
    assert!(
        written.contains("# imported from Claude Code by Synchord"),
        "{written}"
    );
    assert!(written.contains("FOO = \"secret-value\""), "{written}");
    assert!(written.contains("Bash(git *)"), "{written}");
    assert!(written.contains("Bearer SECRET"), "{written}");
    assert!(written.contains("extra_rule_dirs"), "{written}");
    assert!(written.contains("extra_skill_dirs"), "{written}");
    assert!(!written.contains("[skills]"), "{written}");
    assert!(!written.contains("secret rule body"), "{written}");
    assert!(!written.contains("secret skill body"), "{written}");
    assert_eq!(written.matches("FOO =").count(), 1);

    let hooks = std::fs::read_to_string(
        harness
            .root
            .path()
            .join(".grok")
            .join("hooks")
            .join("imported-from-claude.json"),
    )
    .unwrap();
    assert!(hooks.contains("\"timeout\": 2"), "{hooks}");
    assert!(hooks.contains("failClosed"), "{hooks}");
    assert!(hooks.contains("echo hi"), "{hooks}");
    assert!(!hooks.contains("secret-prompt"), "{hooks}");
    assert!(!hooks.contains("skipped-matcher"), "{hooks}");

    harness.drain();
    let again = rpc(
        &harness.client,
        "session.grokImport.run",
        json!({"sessionId": session, "confirmed": true}),
    )
    .await;
    assert_eq!(again["wroteConfig"], false);
    assert_eq!(again["wroteHooks"], false);
    assert_eq!(
        std::fs::read_to_string(&config)
            .unwrap()
            .matches("FOO =")
            .count(),
        1
    );
}
