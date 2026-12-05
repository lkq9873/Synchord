//! Bringing Claude Code's and Codex's configuration into Muse Code
//! (`session.museImport.*`): previewed whole, written only once
//! confirmed, parsed before and read back after. All homes are this
//! test's own; the Muse stand-in only serves the conversation.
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

struct Import {
    root: tempfile::TempDir,
    rpc: RpcClient,
    session: Value,
    #[allow(dead_code)]
    child: tokio::process::Child,
}

impl Import {
    async fn start() -> Self {
        let root = tempfile::tempdir().unwrap();
        let stand_in = root.path().join("muse");
        std::fs::write(&stand_in, include_str!("fixtures/muse-health.py")).unwrap();
        std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
        let workspace = root.path().join("workspace");
        std::fs::create_dir(&workspace).unwrap();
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
        let (rpc, mut inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        tokio::spawn(async move { while inbox.recv().await.is_some() {} });
        let created = call(
            &rpc,
            "session.create",
            json!({"agent":"muse","workspacePath":workspace,"transport":"msp"}),
        )
        .await
        .unwrap();
        let session = created["snapshot"]["sessionId"].clone();
        Self {
            root,
            rpc,
            session,
            child,
        }
    }

    fn plant(&self, relative: &str, content: &str) {
        let path = self.root.path().join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn read(&self, relative: &str) -> String {
        std::fs::read_to_string(self.root.path().join(relative)).unwrap()
    }

    async fn preview(&self, source: &str) -> Result<Value, String> {
        call(
            &self.rpc,
            "session.museImport.preview",
            json!({"sessionId":self.session,"source":source}),
        )
        .await
    }

    async fn run(&self, source: &str, confirmed: bool) -> Result<Value, String> {
        call(
            &self.rpc,
            "session.museImport.run",
            json!({"sessionId":self.session,"source":source,"confirmed":confirmed}),
        )
        .await
    }
}

#[tokio::test]
async fn claude_code_config_is_previewed_then_copied_and_never_overwritten() {
    let import = Import::start().await;
    import.plant(
        ".claude/settings.json",
        r#"{"model": "claude-x", "env": {"A": "1"}, "mcpServers": {"from-settings": {"type": "stdio", "command": "/bin/true"}}}"#,
    );
    import.plant(
        ".claude.json",
        r#"{"mcpServers": {"alpha": {"type": "stdio", "command": "/bin/echo", "args": ["hi"], "env": {"K": "V"}}, "beta": {"type": "http", "url": "https://example.invalid/mcp"}}}"#,
    );
    import.plant(".claude/CLAUDE.md", "# Claude rules\nBe careful.\n");

    let preview = import.preview("claude_code").await.unwrap();
    let names: Vec<&str> = preview["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect();
    for expected in ["alpha", "beta"] {
        assert!(names.contains(&expected), "{names:?}");
    }
    // A server named only in Claude Code's settings.json is not Claude
    // Code's configuration (it never reads them there): named as left,
    // never offered as a copy. The instruction file Muse Code reads as
    // it stands is named the same way.
    assert!(
        names
            .iter()
            .any(|name| name.contains("from-settings") && name.contains("does not read")),
        "{names:?}"
    );
    assert!(
        names
            .iter()
            .any(|name| name.contains("instruction file") && name.contains("not copied")),
        "{names:?}"
    );
    assert!(
        names.iter().any(|name| name.contains("model choice")),
        "{names:?}"
    );
    assert_eq!(preview["itemsOmitted"], 0);
    // A preview writes nothing.
    assert!(
        !import
            .root
            .path()
            .join("config/muse/settings.json")
            .exists()
    );

    let refused = import.run("claude_code", false).await.unwrap_err();
    assert!(refused.contains("Confirm this"), "{refused}");
    assert!(
        !import
            .root
            .path()
            .join("config/muse/settings.json")
            .exists()
    );

    let ran = import.run("claude_code", true).await.unwrap();
    assert_eq!(ran["wroteSettings"], true);
    // No AGENTS.md is written: Muse Code reads Claude Code's file live,
    // and a copy would freeze what the person keeps editing there.
    assert_eq!(ran["wroteAgents"], false);
    let settings: Value = serde_json::from_str(&import.read("config/muse/settings.json")).unwrap();
    assert_eq!(settings["mcpServers"]["alpha"]["type"], "stdio");
    assert_eq!(settings["mcpServers"]["alpha"]["command"], "/bin/echo");
    assert_eq!(settings["mcpServers"]["alpha"]["env"]["K"], "V");
    assert_eq!(settings["mcpServers"]["beta"]["type"], "http");
    assert!(settings["mcpServers"]["from-settings"].is_null());
    assert!(!import.root.path().join("config/muse/AGENTS.md").exists());

    // Again: everything is already Muse's and stays exactly as it is.
    let before = import.read("config/muse/settings.json");
    let again = import.preview("claude_code").await.unwrap();
    assert_eq!(again["empty"], true);
    let ran = import.run("claude_code", true).await.unwrap();
    assert_eq!(ran["wroteSettings"], false);
    assert!(
        ran["skipped"]
            .as_array()
            .unwrap()
            .iter()
            .any(|skip| skip.as_str().unwrap().contains("already"))
    );
    assert_eq!(import.read("config/muse/settings.json"), before);
}

#[tokio::test]
async fn codex_config_is_copied_and_a_malformed_source_writes_nothing() {
    let import = Import::start().await;
    import.plant(
        ".codex/config.toml",
        "model = \"gpt-x\"\n\n[mcp_servers.gamma]\ncommand = \"/bin/false\"\nargs = [\"--sample\"]\n\n[mcp_servers.gamma.env]\nTOKEN = \"x\"\n",
    );
    import.plant(".codex/AGENTS.md", "# Codex rules\n");
    let preview = import.preview("codex").await.unwrap();
    let names: Vec<&str> = preview["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"gamma"), "{names:?}");
    let ran = import.run("codex", true).await.unwrap();
    assert_eq!(ran["wroteSettings"], true);
    let settings: Value = serde_json::from_str(&import.read("config/muse/settings.json")).unwrap();
    assert_eq!(settings["mcpServers"]["gamma"]["command"], "/bin/false");
    assert_eq!(settings["mcpServers"]["gamma"]["env"]["TOKEN"], "x");

    // A source that does not parse refuses the whole import.
    import.plant(".claude.json", "{not json");
    let refused = import.preview("claude_code").await.unwrap_err();
    assert!(refused.contains("nothing was imported"), "{refused}");
    let before = import.read("config/muse/settings.json");
    assert!(import.run("claude_code", true).await.is_err());
    assert_eq!(import.read("config/muse/settings.json"), before);
}

#[cfg(unix)]
#[tokio::test]
async fn a_linked_settings_file_is_written_through() {
    let import = Import::start().await;
    import.plant(
        ".claude.json",
        r#"{"mcpServers": {"alpha": {"type": "stdio", "command": "/bin/echo"}}}"#,
    );
    let real = import.root.path().join("real-settings.json");
    std::fs::write(&real, "{}").unwrap();
    let linked = import.root.path().join("config/muse/settings.json");
    std::fs::create_dir_all(linked.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&real, &linked).unwrap();
    let ran = import.run("claude_code", true).await.unwrap();
    assert_eq!(ran["wroteSettings"], true);
    // The link still stands; the file it names holds the copy.
    assert!(
        std::fs::symlink_metadata(&linked)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    let landed: Value = serde_json::from_str(&std::fs::read_to_string(&real).unwrap()).unwrap();
    assert_eq!(landed["mcpServers"]["alpha"]["command"], "/bin/echo");
}

// ---------------------------------------------------------------------
// Review round 14: failing proofs. Each names what Muse Code 1.4.24 and
// Codex 0.171.0 themselves answered, measured in isolated homes with the
// installed binaries (`muse mcp list --json`, `muse mcp add-json`,
// `codex mcp list --json`); no model ran.
// ---------------------------------------------------------------------

fn muse_settings(import: &Import) -> Value {
    match std::fs::read_to_string(import.root.path().join("config/muse/settings.json")) {
        Ok(text) => serde_json::from_str(&text).unwrap(),
        Err(_) => json!({}),
    }
}

fn kinds_of(preview: &Value, name: &str) -> Vec<String> {
    preview["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["name"].as_str().unwrap().contains(name))
        .map(|item| item["kind"].as_str().unwrap().to_owned())
        .collect()
}

/// Codex lists `enabled = false` as `"enabled": false` / `disabled`, and
/// Muse Code has the same key (`"enabled": false` reads back
/// `status: disabled`). The import drops the key, and Muse Code's default
/// is enabled: a server the person switched off starts with every Muse
/// Code process from then on.
#[tokio::test]
async fn a_server_switched_off_in_codex_is_not_switched_on_in_muse() {
    let import = Import::start().await;
    import.plant(
        ".codex/config.toml",
        "[mcp_servers.off]\ncommand = \"/bin/echo\"\nargs = [\"hi\"]\nenabled = false\n",
    );
    let preview = import.preview("codex").await.unwrap();
    let ran = import.run("codex", true).await.unwrap();
    let settings = muse_settings(&import);
    let off = &settings["mcpServers"]["off"];
    assert!(
        off.is_null() || off["enabled"] == json!(false),
        "Codex had this server switched off; Muse Code's settings now hold it switched on: {off}\npreview: {preview}\nrun: {ran}"
    );
}

/// Codex's `enabled_tools` / `disabled_tools` narrow a server to the
/// tools the person allowed; Muse Code reads the same two keys. The
/// import drops both, so Muse Code is handed every tool of the server.
#[tokio::test]
async fn a_codex_server_keeps_the_tools_it_was_narrowed_to() {
    let import = Import::start().await;
    import.plant(
        ".codex/config.toml",
        "[mcp_servers.narrow]\ncommand = \"/bin/echo\"\nenabled_tools = [\"read_only\"]\ndisabled_tools = [\"delete_everything\"]\n",
    );
    let preview = import.preview("codex").await.unwrap();
    let ran = import.run("codex", true).await.unwrap();
    let settings = muse_settings(&import);
    let narrow = &settings["mcpServers"]["narrow"];
    assert!(
        narrow.is_null()
            || (narrow["enabled_tools"] == json!(["read_only"])
                && narrow["disabled_tools"] == json!(["delete_everything"])),
        "Codex held this server to one tool and denied another; Muse Code's copy has neither limit: {narrow}\npreview: {preview}\nrun: {ran}"
    );
}

/// Muse Code 1.4.24 takes `stdio` and `streamable-http` (`http` reads as
/// the latter). `sse` it refuses: `muse mcp add-json` answers "Refusing
/// to write: the new entry is invalid (field .../type: InvalidEnumValue)"
/// and a settings file holding one is read with "optional MCP server ...
/// failed (invalid_enum_value) and was omitted" at every start. The
/// import writes it all the same and counts it as copied.
#[tokio::test]
async fn a_claude_code_sse_server_is_named_skipped_not_written_for_muse_to_refuse() {
    let import = Import::start().await;
    import.plant(
        ".claude.json",
        r#"{"mcpServers": {"stream": {"type": "sse", "url": "https://example.invalid/sse"}}}"#,
    );
    let preview = import.preview("claude_code").await.unwrap();
    assert_eq!(
        kinds_of(&preview, "stream"),
        ["skipped"],
        "an SSE server is one Muse Code does not take: {preview}"
    );
    let ran = import.run("claude_code", true).await.unwrap();
    let settings = muse_settings(&import);
    assert!(
        settings["mcpServers"]["stream"].is_null(),
        "written in a shape Muse Code refuses: {settings}\nrun: {ran}"
    );
}

/// Every write target is resolved before anything is written, so a
/// refusal that says nothing was written has in fact written nothing.
/// (Round 14 proved this with the instruction file as the second step;
/// that file is no longer copied at all, so the settings file's own
/// link is the refusing target now.)
#[tokio::test]
async fn an_import_refused_as_nothing_written_wrote_nothing() {
    let import = Import::start().await;
    import.plant(
        ".claude.json",
        r#"{"mcpServers": {"alpha": {"type": "stdio", "command": "/bin/echo"}}}"#,
    );
    let muse = import.root.path().join("config/muse");
    std::fs::create_dir_all(&muse).unwrap();
    // Muse Code's settings.json is a link whose target has gone.
    let gone = import.root.path().join("gone-settings.json");
    std::os::unix::fs::symlink(&gone, muse.join("settings.json")).unwrap();
    let refused = import.run("claude_code", true).await.unwrap_err();
    assert!(refused.contains("nothing was written"), "{refused}");
    assert!(
        !gone.exists(),
        "refused with \"{refused}\", yet the settings were written: {}",
        muse_settings(&import)
    );
}

/// Claude Code keeps its own MCP servers in `~/.claude.json`; a
/// `mcpServers` key in `~/.claude/settings.json` it does not read at all
/// (measured on Claude Code 2.1.329 in an isolated home, no model: with
/// one server planted in each file, `claude mcp list` lists the
/// `~/.claude.json` one alone). The import takes both, so a server that
/// never ran in Claude Code is brought into Muse Code as Claude Code's
/// configuration, and starts with every Muse Code process from then on.
#[tokio::test]
async fn a_server_claude_code_itself_never_read_is_not_imported_as_its_configuration() {
    let import = Import::start().await;
    import.plant(
        ".claude/settings.json",
        r#"{"mcpServers": {"dormant": {"type": "stdio", "command": "/bin/true"}}}"#,
    );
    let preview = import.preview("claude_code").await.unwrap();
    assert!(
        !kinds_of(&preview, "dormant").contains(&"mcp".to_owned()),
        "offered as one of Claude Code's servers, which Claude Code does not read from this file: {preview}"
    );
    let _ = import.run("claude_code", true).await;
    let settings = muse_settings(&import);
    assert!(
        settings["mcpServers"]["dormant"].is_null(),
        "a server Claude Code never ran now starts with Muse Code: {settings}"
    );
}
