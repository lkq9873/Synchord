#![cfg(unix)]
//! Tools & extensions for Antigravity through its desktop server: what its
//! CLI listed and changed until 1.10.0, with the CLI never started.

use std::{path::PathBuf, process::Stdio, time::Duration};

use serde_json::{Value, json};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    rpc: RpcClient,
    workspace: PathBuf,
}

impl Harness {
    /// `prepare` writes what the person already has before the service starts.
    async fn new(
        installed: bool,
        prepare: impl FnOnce(&std::path::Path, &std::path::Path),
    ) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let fixture =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/antigravity-server.py");
        // The CLI, retired from Synchord in 1.10.0, installed as a person has
        // it: on the path, and named by the override old setups exported.
        // Starting it is a failure.
        let bin = root.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let retired_cli = bin.join("agy");
        std::fs::write(
            &retired_cli,
            "#!/bin/sh\ntouch \"$HOME/cli-was-launched\"\nexit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(&retired_cli, std::fs::Permissions::from_mode(0o755)).unwrap();
        let workspace = root.path().join("workspace");
        std::fs::create_dir(&workspace).unwrap();
        prepare(root.path(), &workspace);
        let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
        command
            .arg("--stdio")
            .env_clear()
            .env(
                "PATH",
                std::env::join_paths([bin.as_path(), "/usr/bin".as_ref(), "/bin".as_ref()])
                    .unwrap(),
            )
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_ANTIGRAVITY_PATH", retired_cli);
        // Without it the component is looked for where it is installed, in
        // this empty home: not installed.
        if installed {
            command.env("SYNCHORD_ANTIGRAVITY_SERVER_PATH", fixture);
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
        Self {
            root,
            child,
            rpc,
            workspace,
        }
    }

    fn scope(&self) -> Value {
        json!({"agent": "antigravity", "workspacePath": self.workspace})
    }

    async fn read(&self) -> Value {
        self.rpc
            .call("agent.extensions", self.scope())
            .await
            .unwrap()
    }

    fn config(&self, name: &str) -> Value {
        let path = self.root.path().join(".gemini/config").join(name);
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    async fn apply(&self, kind: &str, entry: &Value, action: &str) -> Result<Value, String> {
        let mut params = self.scope();
        params["kind"] = json!(kind);
        params["reference"] = entry["management"]["reference"].clone();
        params["action"] = json!(action);
        self.rpc
            .call("agent.extension.apply", params)
            .await
            .map_err(|error| error.to_string())
    }

    async fn stop(mut self) {
        assert!(
            !self.root.path().join("cli-was-launched").exists(),
            "Antigravity's CLI was started"
        );
        self.rpc.call("agentd.shutdown", json!({})).await.unwrap();
        assert!(
            timeout(Duration::from_secs(10), self.child.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
    }
}

fn section<'a>(inventory: &'a Value, kind: &str) -> &'a Value {
    inventory["sections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|section| section["kind"] == kind)
        .unwrap_or_else(|| panic!("no {kind} section in {inventory}"))
}

fn entry<'a>(inventory: &'a Value, kind: &str, name: &str) -> &'a Value {
    section(inventory, kind)["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == name)
        .unwrap_or_else(|| panic!("no {name} among the {kind} of {inventory}"))
}

fn actions(entry: &Value) -> Vec<&str> {
    entry["management"]["actions"]
        .as_array()
        .map(|actions| actions.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

fn write(path: PathBuf, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// What a person who used the CLI has: its files are the server's too.
fn customized(home: &std::path::Path, workspace: &std::path::Path) {
    let config = home.join(".gemini/config");
    write(
        config.join("mcp_config.json"),
        r#"{"mcpServers": {
            "fixture-tools": {"command": "/opt/PRIVATE_COMMAND", "args": ["--key", "PRIVATE_ARG"], "env": {"TOKEN": "PRIVATE_ENV"}},
            "remote": {"serverUrl": "https://example.invalid/mcp?key=PRIVATE_URL", "headers": {"Authorization": "PRIVATE_HEADER"}, "disabled": true}
        }, "keptAsWritten": true}"#,
    );
    write(
        config.join("plugins/kept/plugin.json"),
        r#"{"name": "kept", "version": "0.1.0", "description": "A plugin the CLI installed."}"#,
    );
    write(
        config.join("plugins/kept/skills/from-plugin/SKILL.md"),
        "---\nname: from-plugin\n---\nReply OK.\n",
    );
    write(
        config.join("config.json"),
        r#"{"plugins": {"kept": {"enabled": true}}, "userSettings": {"remoteControlHostname": "kept-as-written"}}"#,
    );
    write(
        config.join("hooks.json"),
        r#"{"global-note": {"PostInvocation": [{"command": "./note.sh"}]}}"#,
    );
    write(
        workspace.join(".agents/hooks.json"),
        r#"{"probe-gate": {"PreToolUse": [{"matcher": "run_command", "hooks": [{"type": "command", "command": "./check.sh", "timeout": 5}]}]},
            "probe-off": {"enabled": false, "Stop": [{"type": "command", "command": "./report.sh"}]}}"#,
    );
    write(
        workspace.join(".agents/skills/ws-skill/SKILL.md"),
        "---\nname: ws-skill\n---\nReply OK.\n",
    );
    write(
        workspace.join(".agents/plugins/with-workspace/plugin.json"),
        r#"{"name": "With the workspace", "description": "Kept in the project."}"#,
    );
}

/// Measured on 2.19.1 beside agy 1.3.0, 2026-10-07: the server lists what
/// the CLI wrote in `~/.gemini/config` and a workspace's `.agents`, and
/// says more of it. The page shows it without the CLI.
#[tokio::test]
async fn everything_the_cli_listed_is_listed_from_the_server_and_nothing_private_with_it() {
    let h = Harness::new(true, customized).await;
    let listed = h.read().await;
    assert_eq!(listed["agent"], "antigravity");
    for kind in ["skills", "plugins", "mcp_servers", "hooks"] {
        assert_eq!(
            section(&listed, kind)["status"],
            "ready",
            "{kind}: {listed}"
        );
        assert_eq!(
            section(&listed, kind)["source"],
            "Antigravity language server"
        );
    }
    assert_eq!(section(&listed, "commands")["status"], "unavailable");
    // What the page offers: a server added for the person, a plugin from a
    // folder, and no per-conversation server (it takes none).
    assert_eq!(listed["mcpAdd"]["scopes"], json!(["user"]));
    assert_eq!(listed["pluginFolder"], true);
    assert_eq!(listed["browserBridge"], false);

    // Skills: its own, the workspace's, and an enabled plugin's.
    let scopes: Vec<_> = section(&listed, "skills")["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|skill| {
            (
                skill["name"].as_str().unwrap(),
                skill["scope"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        scopes,
        [
            ("plugin", "builtin"),
            ("ws-skill", "project"),
            ("from-plugin", "plugin")
        ]
    );
    assert_eq!(entry(&listed, "skills", "ws-skill")["status"], "enabled");

    // Plugins: the person's own can be switched and taken out; one kept with
    // the workspace is shown.
    let kept = entry(&listed, "plugins", "kept");
    assert_eq!(kept["status"], "enabled");
    assert_eq!(kept["scope"], "user");
    assert_eq!(kept["version"], "0.1.0");
    assert_eq!(kept["description"], "A plugin the CLI installed.");
    assert_eq!(actions(kept), ["disable", "remove"]);
    let with_workspace = entry(&listed, "plugins", "with-workspace");
    assert_eq!(with_workspace["scope"], "project");
    assert_eq!(
        with_workspace["description"],
        "With the workspace: Kept in the project."
    );
    assert!(with_workspace.get("management").is_none());

    // MCP servers: by name and switch, with the tools of one that answered.
    let tools = entry(&listed, "mcp_servers", "fixture-tools");
    assert_eq!(tools["status"], "enabled");
    assert_eq!(actions(tools), ["disable", "remove"]);
    assert_eq!(
        tools["tools"],
        json!([{"name": "probe_echo", "description": "Echo the text given."}])
    );
    let remote = entry(&listed, "mcp_servers", "remote");
    assert_eq!(remote["status"], "disabled");
    assert_eq!(actions(remote), ["enable", "remove"]);

    // Hooks: named, switched and placed, with what each runs on.
    let hooks: Vec<_> = section(&listed, "hooks")["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|hook| {
            (
                hook["name"].as_str().unwrap(),
                hook["description"].as_str().unwrap(),
                hook["status"].as_str().unwrap(),
                hook["scope"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        hooks,
        [
            (
                "global-note",
                "PostInvocation · ./note.sh",
                "enabled",
                "user"
            ),
            (
                "probe-gate",
                "PreToolUse · run_command · ./check.sh",
                "enabled",
                "project"
            ),
            ("probe-off", "Stop · ./report.sh", "disabled", "project"),
        ]
    );

    let all = listed.to_string();
    assert!(
        !all.contains("PRIVATE"),
        "a command, a URL, a header, an environment, an error, a skill's text: {all}"
    );
    h.stop().await;
}

#[tokio::test]
async fn servers_and_plugins_are_switched_added_and_taken_out_where_the_cli_kept_them() {
    let h = Harness::new(true, customized).await;
    let listed = h.read().await;

    // An MCP server off, another on, as the server's own switch does it.
    let off = h
        .apply(
            "mcp_servers",
            entry(&listed, "mcp_servers", "fixture-tools"),
            "disable",
        )
        .await
        .unwrap();
    assert_eq!(off["status"], "confirmed", "{off}");
    assert_eq!(
        entry(&off["inventory"], "mcp_servers", "fixture-tools")["status"],
        "disabled"
    );
    let on = h
        .apply(
            "mcp_servers",
            entry(&listed, "mcp_servers", "remote"),
            "enable",
        )
        .await
        .unwrap();
    assert_eq!(on["status"], "confirmed", "{on}");
    let file = h.config("mcp_config.json");
    assert_eq!(file["mcpServers"]["fixture-tools"]["disabled"], true);
    assert!(file["mcpServers"]["remote"].get("disabled").is_none());

    // One taken out: the others, and what else the file holds, stay as written.
    let listed = h.read().await;
    let gone = h
        .apply(
            "mcp_servers",
            entry(&listed, "mcp_servers", "remote"),
            "remove",
        )
        .await
        .unwrap();
    assert_eq!(gone["status"], "confirmed", "{gone}");
    let file = h.config("mcp_config.json");
    assert!(file["mcpServers"].get("remote").is_none());
    assert_eq!(
        file["mcpServers"]["fixture-tools"]["env"]["TOKEN"],
        "PRIVATE_ENV"
    );
    assert_eq!(file["keptAsWritten"], true);

    // One added, in the file's own words.
    let mut add = h.scope();
    add["name"] = json!("added");
    add["scope"] = json!("user");
    add["server"] = json!({"type": "stdio", "command": "npx", "args": ["-y", "demo-mcp"],
        "env": [{"name": "API_KEY", "value": "abc"}]});
    let added = h.rpc.call("agent.mcp.add", add.clone()).await.unwrap();
    assert_eq!(added["status"], "confirmed", "{added}");
    assert_eq!(
        h.config("mcp_config.json")["mcpServers"]["added"],
        json!({"command": "npx", "args": ["-y", "demo-mcp"], "env": {"API_KEY": "abc"}})
    );
    add["server"] = json!({"type": "http", "url": "https://example.com/mcp",
        "headers": [{"name": "Authorization", "value": "Bearer x"}]});
    let again = h
        .rpc
        .call("agent.mcp.add", add.clone())
        .await
        .unwrap_err()
        .to_string();
    assert!(again.contains("already configured"), "{again}");
    add["name"] = json!("by-url");
    assert_eq!(
        h.rpc.call("agent.mcp.add", add).await.unwrap()["status"],
        "confirmed"
    );
    assert_eq!(
        h.config("mcp_config.json")["mcpServers"]["by-url"],
        json!({"serverUrl": "https://example.com/mcp", "headers": {"Authorization": "Bearer x"}})
    );

    // A plugin off and on: only its entry of the shared settings is sent.
    let listed = h.read().await;
    let off = h
        .apply("plugins", entry(&listed, "plugins", "kept"), "disable")
        .await
        .unwrap();
    assert_eq!(off["status"], "confirmed", "{off}");
    assert_eq!(
        actions(entry(&off["inventory"], "plugins", "kept")),
        ["enable", "remove"]
    );
    // Its skill went with it.
    assert!(
        !section(&off["inventory"], "skills")["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|skill| skill["name"] == "from-plugin")
    );
    let settings = h.config("config.json");
    assert_eq!(settings["plugins"]["kept"]["enabled"], false);
    assert_eq!(
        settings["userSettings"]["remoteControlHostname"],
        "kept-as-written"
    );
    let sent: Vec<Value> = std::fs::read_to_string(h.root.path().join("fixture-requests"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|request| request["method"] == "JetboxWriteState")
        .collect();
    assert_eq!(
        sent.iter()
            .map(|request| &request["body"])
            .collect::<Vec<_>>(),
        [&json!({"userConfig": {"plugins": {"kept": {"enabled": false}}}})]
    );

    // And taken out, by the server.
    let gone = h
        .apply(
            "plugins",
            entry(&off["inventory"], "plugins", "kept"),
            "remove",
        )
        .await
        .unwrap();
    assert_eq!(gone["status"], "confirmed", "{gone}");
    assert!(!h.root.path().join(".gemini/config/plugins/kept").exists());

    // A reference from before is not acted on once the thing has gone.
    let stale = h
        .apply("plugins", entry(&listed, "plugins", "kept"), "enable")
        .await
        .unwrap_err();
    assert!(stale.contains("Refresh before trying again"), "{stale}");
    h.stop().await;
}

#[tokio::test]
async fn a_plugin_is_installed_from_a_folder_as_the_cli_installed_one() {
    let h = Harness::new(true, |_, _| {}).await;
    let source = h.root.path().join("made-here");
    write(
        source.join("plugin.json"),
        r#"{"name": "brought", "version": "0.2.0", "description": "Installed from a folder."}"#,
    );
    write(
        source.join("skills/first/SKILL.md"),
        "---\nname: first\n---\nReply OK.\n",
    );
    write(source.join("hooks.json"), "{}");
    let mut install = h.scope();
    install["folder"] = json!(source);
    let installed = h
        .rpc
        .call("agent.plugin.installFolder", install.clone())
        .await
        .unwrap();
    assert_eq!(installed["status"], "confirmed", "{installed}");
    let copy = h.root.path().join(".gemini/config/plugins/brought");
    assert!(copy.join("skills/first/SKILL.md").is_file() && copy.join("hooks.json").is_file());
    let row = entry(&installed["inventory"], "plugins", "brought");
    assert_eq!(row["version"], "0.2.0");
    assert_eq!(actions(row), ["disable", "remove"]);
    // The folder it came from is the person's still.
    assert!(source.join("plugin.json").is_file());

    // The same name again is refused, and what is there stays.
    let again = h
        .rpc
        .call("agent.plugin.installFolder", install.clone())
        .await
        .unwrap_err()
        .to_string();
    assert!(
        again.contains("already has a plugin of that name"),
        "{again}"
    );

    // Only a full path is taken.
    install["folder"] = json!("relative/plugin");
    assert!(
        h.rpc
            .call("agent.plugin.installFolder", install.clone())
            .await
            .is_err()
    );

    // A folder that is no plugin, and one that would bring in a link.
    let plain = h.root.path().join("no-plugin");
    std::fs::create_dir(&plain).unwrap();
    install["folder"] = json!(plain);
    let refused = h
        .rpc
        .call("agent.plugin.installFolder", install.clone())
        .await
        .unwrap_err()
        .to_string();
    assert!(refused.contains("needs a plugin.json there"), "{refused}");
    let linked = h.root.path().join("linked");
    write(linked.join("plugin.json"), r#"{"name": "linked"}"#);
    std::os::unix::fs::symlink("/etc/hostname", linked.join("borrowed")).unwrap();
    install["folder"] = json!(linked);
    assert!(
        h.rpc
            .call("agent.plugin.installFolder", install)
            .await
            .is_err()
    );
    let left: Vec<_> = std::fs::read_dir(h.root.path().join(".gemini/config/plugins"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(left, ["brought"], "nothing half-copied is left");
    h.stop().await;
}

/// The page says what is missing instead of an empty list, and nothing is
/// written for a server that is not there to read it.
#[tokio::test]
async fn without_the_component_the_page_says_so_and_changes_nothing() {
    let h = Harness::new(false, |_, _| {}).await;
    let listed = h.read().await;
    for kind in ["skills", "plugins", "mcp_servers", "hooks"] {
        let section = section(&listed, kind);
        assert_eq!(section["status"], "unavailable", "{listed}");
        assert!(
            section["detail"]
                .as_str()
                .unwrap()
                .contains("desktop server component is not installed"),
            "{section}"
        );
    }
    let mut add = h.scope();
    add["name"] = json!("added");
    add["scope"] = json!("user");
    add["server"] = json!({"type": "stdio", "command": "npx"});
    assert!(h.rpc.call("agent.mcp.add", add).await.is_err());
    let folder = h.root.path().join("plugin");
    write(folder.join("plugin.json"), r#"{"name": "brought"}"#);
    let mut install = h.scope();
    install["folder"] = json!(folder);
    assert!(
        h.rpc
            .call("agent.plugin.installFolder", install)
            .await
            .is_err()
    );
    assert!(!h.root.path().join(".gemini").exists());
    h.stop().await;
}
