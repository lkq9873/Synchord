//! Production RPC/CLI dispatch and state verification with isolated owned peers.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{
    os::unix::fs::PermissionsExt,
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};
use synchord_protocol::{RpcClient, RpcInbound, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    rpc: RpcClient,
    notes: Arc<Mutex<Vec<(String, Value)>>>,
}
impl Harness {
    async fn new(case: &str) -> Self {
        Self::new_with(case, include_str!("fixtures/extension-management.py")).await
    }
    /// The same harness with another `muse` peer: one that also serves
    /// sessions, for switches a live conversation's host takes.
    async fn new_with(case: &str, muse: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
        command
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("FIXTURE_CASE", case);
        for (key, name) in [
            ("CODEX", "codex"),
            ("CLAUDE", "claude"),
            ("GROK", "grok"),
            ("MUSE", "muse"),
        ] {
            let path = root.path().join(name);
            let body = if name == "muse" {
                muse
            } else {
                include_str!("fixtures/extension-management.py")
            };
            std::fs::write(&path, body).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            command.env(format!("SYNCHORD_{key}_PATH"), path);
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
        let notes = Arc::new(Mutex::new(Vec::new()));
        let received = Arc::clone(&notes);
        tokio::spawn(async move {
            while let Some(message) = inbox.recv().await {
                if let RpcInbound::Notification(note) = message {
                    received.lock().unwrap().push((note.method, note.params));
                }
            }
        });
        Self {
            root,
            child,
            rpc,
            notes,
        }
    }
    /// The first notification of `method`, waiting for it a while.
    async fn notification(&self, method: &str) -> Value {
        timeout(Duration::from_secs(20), async {
            loop {
                if let Some((_, params)) = self
                    .notes
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|(name, _)| name == method)
                {
                    return params.clone();
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap()
    }
    async fn call(&self, method: &str, params: Value) -> Value {
        timeout(Duration::from_secs(20), self.rpc.call(method, params))
            .await
            .unwrap()
            .unwrap()
    }
    async fn read(&self, agent: &str, session: Option<&Value>) -> Value {
        self.call(
            "agent.extensions",
            json!({"agent":agent,"workspacePath":self.root.path(),"sessionId":session}),
        )
        .await
    }
    fn operation(&self, data: &Value, kind: &str, action: &str) -> Value {
        json!({"agent":data["agent"],"workspacePath":data["workspacePath"],"sessionId":data["sessionId"],"kind":kind,"action":action,"reference":entry(data,kind)["management"]["reference"]})
    }
    fn mutations(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("calls.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|row| row.get("mutation").is_some())
            .collect()
    }
    fn serve_calls(&self, method: &str) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|row| row.get("serve").and_then(Value::as_str) == Some(method))
            .collect()
    }
    async fn stop(mut self) {
        self.call("agentd.shutdown", json!({})).await;
        timeout(Duration::from_secs(5), self.child.wait())
            .await
            .unwrap()
            .unwrap();
    }
}
fn section<'a>(data: &'a Value, kind: &str) -> &'a Value {
    data["sections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["kind"] == kind)
        .unwrap()
}
fn entry<'a>(data: &'a Value, kind: &str) -> &'a Value {
    &section(data, kind)["entries"][0]
}

/// The four Agents asked through their CLIs. Antigravity's settings are its
/// desktop server's: `antigravity_server_extensions`.
#[tokio::test]
async fn four_agents_change_native_settings_without_claiming_unknown_or_live_state() {
    let h = Harness::new("").await;
    for (agent, kinds) in [
        ("codex", vec!["skills", "plugins", "mcp_servers", "apps"]),
        ("claude", vec!["plugins"]),
        ("grok", vec!["plugins", "mcp_servers"]),
        ("muse", vec!["skills"]),
    ] {
        let mut inventory = h.read(agent, None).await;
        for kind in kinds {
            for action in ["disable", "enable"] {
                let result = h
                    .call(
                        "agent.extension.apply",
                        h.operation(&inventory, kind, action),
                    )
                    .await;
                assert!(!result.to_string().contains("PRIVATE_SENTINEL"));
                assert_eq!(result["effect"], "configuration");
                assert_eq!(result["scope"], "user");
                let unknown = kind == "plugins" && agent == "grok";
                assert_eq!(
                    result["status"],
                    if unknown { "accepted" } else { "confirmed" },
                    "{agent} {kind} {action}"
                );
                inventory = result["inventory"].clone();
                if !unknown {
                    assert_eq!(
                        entry(&inventory, kind)["status"],
                        if action == "enable" {
                            "enabled"
                        } else {
                            "disabled"
                        }
                    );
                }
            }
        }
    }
    for agent in ["codex", "claude", "grok", "muse"] {
        let value: Value = serde_json::from_str(
            &std::fs::read_to_string(h.root.path().join(format!("{agent}-extensions.json")))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(value["unrelated"], "preserved");
    }
    assert_eq!(h.mutations().len(), 16);
    h.stop().await;
}

#[tokio::test]
async fn stale_foreign_and_ambiguous_references_never_mutate() {
    let h = Harness::new("").await;
    let data = h.read("codex", None).await;
    let original = h.operation(&data, "skills", "disable");
    let mut foreign = original.clone();
    foreign["agent"] = json!("muse");
    assert!(h.rpc.call("agent.extension.apply", foreign).await.is_err());
    let other = h.root.path().join("other");
    std::fs::create_dir(&other).unwrap();
    let mut foreign = original.clone();
    foreign["workspacePath"] = json!(other);
    assert!(h.rpc.call("agent.extension.apply", foreign).await.is_err());
    let mut forged = original.clone();
    forged["reference"] = json!(
        original["reference"]
            .as_str()
            .unwrap()
            .replace("SKILL.md", "another.md")
    );
    assert!(h.rpc.call("agent.extension.apply", forged).await.is_err());
    std::fs::write(h.root.path().join("removed"), "").unwrap();
    assert!(h.rpc.call("agent.extension.apply", original).await.is_err());
    assert!(h.mutations().is_empty());
    h.stop().await;
    let h = Harness::new("duplicate").await;
    let data = h.read("grok", None).await;
    assert!(
        section(&data, "plugins")["entries"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e.get("management").is_none())
    );
    h.stop().await;
}

#[tokio::test]
async fn failed_acknowledgements_are_redacted_and_not_retried() {
    let h = Harness::new("failed-ack").await;
    let data = h.read("muse", None).await;
    let error = h
        .rpc
        .call(
            "agent.extension.apply",
            h.operation(&data, "skills", "disable"),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(!error.contains("PRIVATE_SENTINEL"));
    assert!(error.contains("may have changed configuration"));
    assert_eq!(h.mutations().len(), 1);
    assert_eq!(
        entry(&h.read("muse", None).await, "skills")["status"],
        "disabled"
    );
    h.stop().await;
    let h = Harness::new("post-read-failed").await;
    let data = h.read("muse", None).await;
    let result = h
        .call(
            "agent.extension.apply",
            h.operation(&data, "skills", "disable"),
        )
        .await;
    assert_eq!(result["status"], "unconfirmed");
    assert!(!result.to_string().contains("PRIVATE_SENTINEL"));
    assert_eq!(h.mutations().len(), 1);
    h.stop().await;
}

#[tokio::test]
async fn claude_mcp_operations_are_bound_to_the_live_process_and_protect_the_bridge() {
    let h = Harness::new("").await;
    // Without its conversation a configured server can only be taken out
    // of its configuration.
    let data = h.read("claude", None).await;
    let management = &entry(&data, "mcp_servers")["management"];
    assert_eq!(management["actions"], json!(["remove"]));
    assert_eq!(management["scope"], "user");
    assert_eq!(management["effect"], "configuration");
    let session = h
        .call(
            "session.create",
            json!({"agent":"claude","workspacePath":h.root.path(),"transport":"native"}),
        )
        .await["snapshot"]["sessionId"]
        .clone();
    let mut data = h.read("claude", Some(&session)).await;
    // The browser bridge the conversation was given is Synchord's, named on
    // the page's last line rather than listed as one of the person's servers.
    assert!(named(&data, "synchord_browser").is_none());
    assert!(named(&h.read("claude", None).await, "synchord_browser").is_none());
    let management = &entry(&data, "mcp_servers")["management"];
    assert_eq!(
        management["actions"],
        json!(["disable", "reconnect", "remove"])
    );
    assert_eq!(management["removesFrom"], "user");
    for action in ["disable", "enable", "reconnect"] {
        let operation = h.operation(&data, "mcp_servers", action);
        let result = h.call("agent.extension.apply", operation).await;
        assert_eq!(result["status"], "confirmed");
        assert_eq!(result["effect"], "conversation");
        data = result["inventory"].clone();
    }
    // Added beside its conversation, then taken out of the configuration
    // it was written to, not merely switched off in the conversation.
    let result = h
        .call(
            "agent.mcp.add",
            json!({"agent":"claude","workspacePath":h.root.path(),"sessionId":session,"name":"added",
                "server":{"type":"stdio","command":"npx","args":[],"env":[]},"scope":"user"}),
        )
        .await;
    assert_eq!(result["status"], "confirmed");
    let added = named(&result["inventory"], "added").unwrap();
    assert_eq!(added["management"]["scope"], "conversation");
    let mut remove = h.operation(&result["inventory"], "mcp_servers", "remove");
    remove["reference"] = added["management"]["reference"].clone();
    let result = h.call("agent.extension.apply", remove).await;
    assert_eq!(result["status"], "confirmed");
    assert_eq!(result["scope"], "user");
    assert_eq!(result["effect"], "configuration");
    assert!(named(&result["inventory"], "added").is_none());
    let operation = h.operation(&data, "mcp_servers", "disable");
    h.call("session.close", json!({"sessionId":session})).await;
    assert!(
        h.rpc
            .call("agent.extension.apply", operation)
            .await
            .is_err()
    );
    assert_eq!(h.mutations().len(), 5);
    h.stop().await;
}

#[tokio::test]
async fn active_turns_block_configuration_changes_for_the_same_agent() {
    let h = Harness::new("").await;
    let data = h.read("codex", None).await;
    let session = h
        .call(
            "session.create",
            json!({"agent":"codex","workspacePath":h.root.path(),"transport":"native"}),
        )
        .await["snapshot"]["sessionId"]
        .clone();
    h.call(
        "turn.start",
        json!({"sessionId":session,"prompt":"Fixture-only active turn"}),
    )
    .await;
    let error = h
        .rpc
        .call(
            "agent.extension.apply",
            h.operation(&data, "skills", "disable"),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("active turns"));
    assert!(h.mutations().is_empty());
    h.stop().await;
}

impl Harness {
    /// The arguments each `mcp add` and `mcp remove` was run with.
    fn mcp_calls(&self, agent: &str) -> Vec<Vec<String>> {
        std::fs::read_to_string(self.root.path().join("calls.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|row| row["agent"] == agent && row["args"][0] == "mcp")
            .map(|row| serde_json::from_value::<Vec<String>>(row["args"].clone()).unwrap())
            .filter(|args| matches!(args[1].as_str(), "add" | "remove"))
            .collect()
    }
}

fn named<'a>(data: &'a Value, name: &str) -> Option<&'a Value> {
    section(data, "mcp_servers")["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == name)
}

#[tokio::test]
async fn mcp_servers_are_added_and_removed_with_each_agents_own_cli() {
    let h = Harness::new("").await;
    let stdio = json!({"type":"stdio","command":"npx","args":["-y","demo"],"env":[{"name":"API_KEY","value":"PRIVATE_SENTINEL"}]});
    let http = json!({"type":"http","url":"https://example.invalid/mcp","headers":[{"name":"Authorization","value":"PRIVATE_SENTINEL"}]});
    for (agent, cli, server, scope, added, removed) in [
        (
            "codex",
            "codex",
            stdio.clone(),
            "user",
            "mcp add added --env API_KEY=PRIVATE_SENTINEL -- npx -y demo",
            "mcp remove added",
        ),
        (
            "claude",
            "claude",
            http.clone(),
            "project",
            "mcp add -s project --transport http added https://example.invalid/mcp -H Authorization: PRIVATE_SENTINEL",
            "mcp remove -s project added",
        ),
        (
            "grok",
            "grok",
            stdio.clone(),
            "project",
            "mcp add -s project -e API_KEY=PRIVATE_SENTINEL added -- npx -y demo",
            "mcp remove -s project added",
        ),
    ] {
        let inventory = h.read(agent, None).await;
        assert!(
            inventory["mcpAdd"]["scopes"]
                .as_array()
                .unwrap()
                .contains(&json!(scope))
        );
        let result = h
            .call(
                "agent.mcp.add",
                json!({"agent":agent,"workspacePath":h.root.path(),"name":"added","server":server,"scope":scope}),
            )
            .await;
        // The CLI's words and the server's settings stay out of the answer.
        assert!(!result.to_string().contains("PRIVATE_SENTINEL"), "{result}");
        assert_eq!(result["status"], "confirmed", "{agent}");
        assert_eq!(result["effect"], "configuration");
        assert_eq!(result["scope"], scope);
        let entry = named(&result["inventory"], "added").expect("listed after adding");
        assert_eq!(entry["management"]["scope"], scope, "{agent}");
        let mut remove = h.operation(&result["inventory"], "mcp_servers", "remove");
        remove["reference"] = entry["management"]["reference"].clone();
        let result = h.call("agent.extension.apply", remove).await;
        assert_eq!(result["status"], "confirmed", "{agent}");
        assert!(named(&result["inventory"], "added").is_none());
        let calls: Vec<String> = h.mcp_calls(cli).iter().map(|args| args.join(" ")).collect();
        assert_eq!(calls, [added, removed], "{agent}");
    }
    h.stop().await;
}

#[tokio::test]
async fn adding_never_replaces_a_server_or_runs_blind() {
    let h = Harness::new("").await;
    let server = json!({"type":"stdio","command":"npx","args":[],"env":[]});
    // Codex would replace `sample` without a word.
    let error = h
        .rpc
        .call(
            "agent.mcp.add",
            json!({"agent":"codex","workspacePath":h.root.path(),"name":"sample","server":server,"scope":"user"}),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("already configured"), "{error}");
    // Nothing a client sends becomes an option of the CLI.
    for (name, server) in [
        ("--all", server.clone()),
        (
            "ok",
            json!({"type":"stdio","command":"--help","args":[],"env":[]}),
        ),
        (
            "ok",
            json!({"type":"stdio","command":"npx","args":[],"env":[{"name":"A B","value":"x"}]}),
        ),
        (
            "ok",
            json!({"type":"http","url":"file:///etc/passwd","headers":[]}),
        ),
        (
            "ok",
            json!({"type":"http","url":"https://example.invalid","headers":[{"name":"X","value":"y"}]}),
        ),
    ] {
        assert!(
            h.rpc
                .call(
                    "agent.mcp.add",
                    json!({"agent":"codex","workspacePath":h.root.path(),"name":name,"server":server,"scope":"user"}),
                )
                .await
                .is_err(),
            "{name} {server}"
        );
    }
    // Codex keeps servers in user settings only.
    assert!(
        h.rpc
            .call(
                "agent.mcp.add",
                json!({"agent":"codex","workspacePath":h.root.path(),"name":"ok","server":server,"scope":"project"}),
            )
            .await
            .is_err()
    );
    assert!(h.mcp_calls("codex").is_empty());
    h.stop().await;

    // A listing that cannot be read is no proof the name is free.
    let h = Harness::new("mcp-list-fails").await;
    let error = h
        .rpc
        .call(
            "agent.mcp.add",
            json!({"agent":"grok","workspacePath":h.root.path(),"name":"added","server":server,"scope":"user"}),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("could not be read"), "{error}");
    assert!(h.mcp_calls("grok").is_empty());
    h.stop().await;
}

#[tokio::test]
async fn active_turns_block_adding_a_server_for_the_same_agent() {
    let h = Harness::new("").await;
    let session = h
        .call(
            "session.create",
            json!({"agent":"codex","workspacePath":h.root.path(),"transport":"native"}),
        )
        .await["snapshot"]["sessionId"]
        .clone();
    h.call(
        "turn.start",
        json!({"sessionId":session,"prompt":"Fixture-only active turn"}),
    )
    .await;
    let error = h
        .rpc
        .call(
            "agent.mcp.add",
            json!({"agent":"codex","workspacePath":h.root.path(),"name":"added",
                "server":{"type":"stdio","command":"npx","args":[],"env":[]},"scope":"user"}),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("active turns"), "{error}");
    assert!(h.mcp_calls("codex").is_empty());
    h.stop().await;
}

impl Harness {
    fn calls_of(&self, agent: &str) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("calls.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|row| row["agent"] == agent)
            .collect()
    }

    async fn catalog(&self, agent: &str, query: Option<&str>) -> Value {
        self.call(
            "agent.plugins.catalog",
            json!({"agent":agent,"workspacePath":self.root.path(),"query":query}),
        )
        .await
    }
}

fn plugin_named<'a>(data: &'a Value, name: &str) -> Option<&'a Value> {
    section(data, "plugins")["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == name)
}

#[tokio::test]
async fn plugins_are_found_installed_updated_and_uninstalled_through_each_agents_own_interface() {
    let h = Harness::new("").await;
    for (agent, id, listed_as, updates) in [
        ("claude", "extra@fixture", "extra@fixture", true),
        ("codex", "extra@fixture", "extra", false),
        ("grok", "extra@fixture", "extra", true),
    ] {
        let catalog = h.catalog(agent, None).await;
        assert_eq!(catalog["status"], "ready", "{agent} {catalog}");
        assert!(!catalog.to_string().contains("PRIVATE_SENTINEL"));
        let offered = catalog["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .find(|plugin| plugin["id"] == id)
            .unwrap_or_else(|| panic!("{agent} offers {id}: {catalog}"))
            .clone();
        assert_eq!(offered["installed"], false);
        assert_eq!(offered["marketplace"], "fixture");
        let fixture = catalog["marketplaces"]
            .as_array()
            .unwrap()
            .iter()
            .find(|market| market["name"] == "fixture")
            .unwrap();
        assert_eq!(fixture["removable"], true, "{agent}");
        match agent {
            "codex" => {
                assert_eq!(offered["name"], "Extra");
                assert_eq!(offered["featured"], true);
                assert_eq!(offered["category"], "Testing");
                // The remote catalog is shown beside the local one.
                assert!(
                    catalog["plugins"]
                        .to_string()
                        .contains("app@remote-catalog")
                );
            }
            "grok" => assert_eq!(offered["components"], json!(["hooks", "skills"])),
            _ => assert_eq!(offered["installCount"], 5),
        }
        assert_eq!(
            catalog["installScopes"],
            if agent == "claude" {
                json!(["user", "project", "local"])
            } else {
                json!([])
            }
        );
        let searched = h.catalog(agent, Some("EXTRA fixture")).await;
        assert_eq!(searched["total"], 1, "{agent} {searched}");

        let installed = h
            .call(
                "agent.plugin.install",
                json!({"agent":agent,"workspacePath":h.root.path(),"plugin":id}),
            )
            .await;
        assert!(
            !installed.to_string().contains("PRIVATE_SENTINEL"),
            "{installed}"
        );
        assert_eq!(installed["status"], "confirmed", "{agent} {installed}");
        assert_eq!(installed["effect"], "configuration");
        assert_eq!(
            installed["signInNeeded"],
            if agent == "codex" {
                json!([{"name":"Fixture App","url":"https://chatgpt.example.invalid/apps/fixture-app"}])
            } else {
                Value::Null
            }
        );
        let row = plugin_named(&installed["inventory"], listed_as)
            .unwrap()
            .clone();
        let actions = row["management"]["actions"].as_array().unwrap().clone();
        assert!(actions.contains(&json!("remove")), "{agent} {row}");
        assert_eq!(actions.contains(&json!("update")), updates, "{agent} {row}");
        // The catalog knows at once.
        let catalog = h.catalog(agent, Some("extra")).await;
        assert_eq!(
            catalog["plugins"][0]["installed"], true,
            "{agent} {catalog}"
        );
        // Asked twice, the second is refused rather than repeated.
        assert!(
            h.rpc
                .call(
                    "agent.plugin.install",
                    json!({"agent":agent,"workspacePath":h.root.path(),"plugin":id}),
                )
                .await
                .is_err()
        );

        let mut operation = h.operation(&installed["inventory"], "plugins", "remove");
        operation["reference"] = row["management"]["reference"].clone();
        if updates {
            operation["action"] = json!("update");
            let updated = h.call("agent.extension.apply", operation.clone()).await;
            assert_eq!(updated["status"], "accepted", "{agent} {updated}");
            operation["action"] = json!("remove");
        }
        let removed = h.call("agent.extension.apply", operation).await;
        assert_eq!(removed["status"], "confirmed", "{agent} {removed}");
        assert!(plugin_named(&removed["inventory"], listed_as).is_none());
        assert_eq!(
            h.catalog(agent, Some("extra")).await["plugins"][0]["installed"],
            false
        );
    }
    let args = |agent: &str| -> Vec<String> {
        h.calls_of(agent)
            .iter()
            .filter(|call| {
                call["args"][0] == "plugin"
                    && matches!(
                        call["args"][1].as_str(),
                        Some("install" | "uninstall" | "update")
                    )
            })
            .map(|call| {
                call["args"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|arg| arg.as_str().unwrap())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect()
    };
    assert_eq!(
        args("claude"),
        [
            "plugin install extra@fixture --scope user --json",
            "plugin update extra@fixture --scope user --json",
            "plugin uninstall extra@fixture --scope user --json"
        ]
    );
    assert_eq!(
        args("grok"),
        [
            "plugin install extra@fixture --trust",
            "plugin update extra",
            "plugin uninstall extra"
        ]
    );
    // Codex installs and uninstalls through its app-server.
    let codex: Vec<Value> = h
        .calls_of("codex")
        .into_iter()
        .filter(|call| {
            call["mutation"]
                .as_str()
                .is_some_and(|m| m.starts_with("plugin-"))
        })
        .collect();
    assert_eq!(codex.len(), 2);
    assert_eq!(codex[1]["params"], json!({"pluginId": "extra@fixture"}));
    h.stop().await;
}

#[tokio::test]
async fn plugin_installs_are_refused_unless_the_catalog_offers_them() {
    let h = Harness::new("").await;
    for (agent, params) in [
        ("claude", json!({"plugin":"missing@fixture"})),
        ("claude", json!({"plugin":"--help"})),
        ("claude", json!({"plugin":"sample@fixture"})),
        ("codex", json!({"plugin":"extra@fixture","scope":"project"})),
        ("antigravity", json!({"plugin":"extra@fixture"})),
        ("muse", json!({"plugin":"extra@fixture"})),
    ] {
        let mut request = json!({"agent":agent,"workspacePath":h.root.path()});
        request
            .as_object_mut()
            .unwrap()
            .extend(params.as_object().unwrap().clone());
        assert!(
            h.rpc.call("agent.plugin.install", request).await.is_err(),
            "{agent} {params}"
        );
    }
    // Antigravity has a marketplace now (its own, 2.34.0); with no language
    // server here it cannot be read, which is said, not called empty.
    let catalog = h.catalog("antigravity", None).await;
    assert_eq!(catalog["status"], "error", "{catalog}");
    assert_eq!(catalog["addsMarketplaces"], false);
    assert!(
        h.calls_of("claude")
            .iter()
            .all(|call| call["args"][1] != "install")
    );
    // Claude Code installs where it is asked.
    let installed = h
        .call(
            "agent.plugin.install",
            json!({"agent":"claude","workspacePath":h.root.path(),"plugin":"extra@fixture","scope":"project"}),
        )
        .await;
    assert_eq!(installed["scope"], "project");
    assert!(h.calls_of("claude").iter().any(|call| call["args"]
        == json!([
            "plugin",
            "install",
            "extra@fixture",
            "--scope",
            "project",
            "--json"
        ])));
    h.stop().await;
}

#[tokio::test]
async fn marketplaces_are_added_and_removed_as_the_agent_lists_them() {
    let h = Harness::new("").await;
    for agent in ["claude", "codex", "grok"] {
        let change =
            |change: Value| json!({"agent":agent,"workspacePath":h.root.path(),"change":change});
        let added = h
            .call(
                "agent.plugin.marketplace",
                change(json!({"type":"add","source":"/somewhere/newmarket"})),
            )
            .await;
        assert_eq!(added["status"], "confirmed", "{agent} {added}");
        assert!(!added.to_string().contains("PRIVATE_SENTINEL"));
        let catalog = h.catalog(agent, None).await;
        let market = catalog["marketplaces"]
            .as_array()
            .unwrap()
            .iter()
            .find(|market| market["name"] == "newmarket")
            .unwrap_or_else(|| panic!("{agent} {catalog}"))
            .clone();
        assert_eq!(market["removalUninstalls"], agent == "grok");
        let removed = h
            .call(
                "agent.plugin.marketplace",
                change(json!({"type":"remove","name":"newmarket"})),
            )
            .await;
        assert_eq!(removed["status"], "confirmed", "{agent} {removed}");
        for refused in [
            json!({"type":"add","source":"--help"}),
            json!({"type":"remove","name":"never-listed"}),
        ] {
            assert!(
                h.rpc
                    .call("agent.plugin.marketplace", change(refused.clone()))
                    .await
                    .is_err(),
                "{agent} {refused}"
            );
        }
    }
    // Codex's own marketplace is not the user's to remove.
    let catalog = h.catalog("codex", None).await;
    assert!(
        catalog["marketplaces"]
            .as_array()
            .unwrap()
            .iter()
            .any(|market| market["name"] == "remote-catalog" && market["removable"] == false)
    );
    assert!(
        h.rpc
            .call(
                "agent.plugin.marketplace",
                json!({"agent":"codex","workspacePath":h.root.path(),
                    "change":{"type":"remove","name":"remote-catalog"}}),
            )
            .await
            .is_err()
    );
    h.stop().await;
}

#[tokio::test]
async fn an_open_claude_conversation_reloads_its_plugins_once_they_show() {
    let h = Harness::new("").await;
    let session = h
        .call(
            "session.create",
            json!({"agent":"claude","workspacePath":h.root.path(),"transport":"native"}),
        )
        .await["snapshot"]["sessionId"]
        .clone();
    let installed = h
        .call(
            "agent.plugin.install",
            json!({"agent":"claude","workspacePath":h.root.path(),"sessionId":session,"plugin":"extra@fixture"}),
        )
        .await;
    assert_eq!(installed["status"], "confirmed");
    let reloaded = h
        .call(
            "agent.plugins.reload",
            json!({"agent":"claude","workspacePath":h.root.path(),"sessionId":session}),
        )
        .await;
    assert!(!reloaded.to_string().contains("PRIVATE_SENTINEL"));
    assert_eq!(reloaded["status"], "confirmed", "{reloaded}");
    assert_eq!(reloaded["effect"], "conversation");
    // The first answer was stale; the second had the new plugin.
    let reloads = h
        .calls_of("claude")
        .iter()
        .filter(|call| call["reload"] == true)
        .count();
    assert_eq!(reloads, 2);
    // Its commands reach the conversation.
    let snapshot = h
        .call("session.snapshot", json!({"sessionId":session}))
        .await;
    assert!(
        snapshot["commands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|command| command["name"] == "extra:hello"),
        "{}",
        snapshot["commands"]
    );
    let events = h
        .call("session.events", json!({"sessionId":session,"afterSeq":0}))
        .await;
    assert!(
        events["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["event"]["type"] == "commands_changed")
    );
    // Only an open Claude Code conversation, named.
    for params in [
        json!({"agent":"claude","workspacePath":h.root.path()}),
        json!({"agent":"codex","workspacePath":h.root.path(),"sessionId":session}),
    ] {
        assert!(
            h.rpc
                .call("agent.plugins.reload", params.clone())
                .await
                .is_err(),
            "{params}"
        );
    }
    h.stop().await;
}

/// Claude Code 2.1.332 lists what comes with it beside the plugins installed
/// from marketplaces; 2.1.329 leaves it out, as the other cases here do. The
/// page offers each of its own a switch alone, said to be built in and
/// without the "unknown" version it is listed with; the directory leaves
/// them out; an open conversation's reload is confirmed at its first answer.
#[tokio::test]
async fn what_comes_with_claude_code_is_switched_and_left_out_of_the_directory() {
    let h = Harness::new("claude-builtins").await;
    let data = h.read("claude", None).await;
    let own = plugin_named(&data, "cc-plugin-privacy@builtin")
        .unwrap()
        .clone();
    assert_eq!(own["scope"], "built-in", "{own}");
    assert!(own.get("version").is_none_or(Value::is_null), "{own}");
    assert_eq!(own["management"]["actions"], json!(["disable"]), "{own}");
    assert_eq!(own["management"]["scope"], "user");
    // The stand-in's marketplace plugin, listed by its name.
    let installed = plugin_named(&data, "sample").unwrap();
    assert_eq!(installed["scope"], "user");
    assert_eq!(
        installed["management"]["actions"],
        json!(["disable", "update", "remove"])
    );
    // Switched off and on again where Claude Code keeps it.
    for action in ["disable", "enable"] {
        let data = h.read("claude", None).await;
        let own = plugin_named(&data, "cc-plugin-privacy@builtin").unwrap();
        let result = h
            .call(
                "agent.extension.apply",
                json!({"agent":"claude","workspacePath":h.root.path(),"kind":"plugins",
                    "action":action,"reference":own["management"]["reference"]}),
            )
            .await;
        assert_eq!(result["status"], "confirmed", "{action} {result}");
    }
    let switched: Vec<_> = h
        .mutations()
        .into_iter()
        .filter(|m| {
            m["mutation"]
                .as_str()
                .is_some_and(|name| name.starts_with("builtin-plugin-"))
        })
        .map(|m| m["args"].clone())
        .collect();
    assert_eq!(
        switched,
        [
            json!([
                "plugin",
                "disable",
                "cc-plugin-privacy@builtin",
                "--scope",
                "user",
                "--json"
            ]),
            json!([
                "plugin",
                "enable",
                "cc-plugin-privacy@builtin",
                "--scope",
                "user",
                "--json"
            ])
        ]
    );
    let catalog = h.catalog("claude", None).await;
    assert_eq!(catalog["status"], "ready", "{catalog}");
    assert!(!catalog.to_string().contains("@builtin"), "{catalog}");
    let session = h
        .call(
            "session.create",
            json!({"agent":"claude","workspacePath":h.root.path(),"transport":"native"}),
        )
        .await["snapshot"]["sessionId"]
        .clone();
    let reloaded = h
        .call(
            "agent.plugins.reload",
            json!({"agent":"claude","workspacePath":h.root.path(),"sessionId":session}),
        )
        .await;
    assert_eq!(reloaded["status"], "confirmed", "{reloaded}");
    let reloads = h
        .calls_of("claude")
        .iter()
        .filter(|call| call["reload"] == true)
        .count();
    assert_eq!(reloads, 1);
    h.stop().await;
}

#[tokio::test]
async fn an_mcp_server_is_signed_in_to_through_the_browser_and_signed_out_again() {
    let h = Harness::new("mcp-oauth").await;
    // Codex: a server waiting for its user's sign-in offers it first.
    let data = h.read("codex", None).await;
    let server = entry(&data, "mcp_servers");
    assert_eq!(server["status"], "needs-auth");
    assert_eq!(
        server["management"]["actions"],
        json!(["sign_in", "disable", "remove"])
    );
    let result = h
        .call(
            "agent.extension.apply",
            h.operation(&data, "mcp_servers", "sign_in"),
        )
        .await;
    // The page opens the address; the browser has yet to come back.
    assert_eq!(result["status"], "accepted");
    assert_eq!(
        result["authorizationUrl"],
        "https://auth.example.invalid/authorize?state=fixture"
    );
    let note = h.notification("agent.extension.signIn").await;
    assert_eq!(
        (&note["agent"], &note["name"], &note["success"]),
        (&json!("codex"), &json!("sample"), &json!(true))
    );
    // Signed in, it can be signed out again, by Codex's CLI.
    let data = h.read("codex", None).await;
    let server = entry(&data, "mcp_servers");
    assert_eq!(server["status"], "enabled");
    assert_eq!(
        server["management"]["actions"],
        json!(["disable", "sign_out", "remove"])
    );
    let result = h
        .call(
            "agent.extension.apply",
            h.operation(&data, "mcp_servers", "sign_out"),
        )
        .await;
    assert_eq!(result["status"], "confirmed");
    assert_eq!(
        entry(&result["inventory"], "mcp_servers")["status"],
        "needs-auth"
    );

    // Claude Code without an open conversation: a process started for the
    // sign-in waits for the browser; only signing in and removing are kept.
    let data = h.read("claude", None).await;
    let server = entry(&data, "mcp_servers");
    assert_eq!(server["status"], "needs-auth");
    assert_eq!(
        server["management"]["actions"],
        json!(["sign_in", "remove"])
    );
    let result = h
        .call(
            "agent.extension.apply",
            h.operation(&data, "mcp_servers", "sign_in"),
        )
        .await;
    assert_eq!(result["status"], "accepted");
    assert!(
        result["authorizationUrl"]
            .as_str()
            .unwrap()
            .starts_with("https://auth.example.invalid/")
    );
    timeout(Duration::from_secs(20), async {
        while h
            .notes
            .lock()
            .unwrap()
            .iter()
            .filter(|(name, _)| name == "agent.extension.signIn")
            .count()
            < 2
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    let claude = h.notes.lock().unwrap()[1..]
        .iter()
        .find(|(name, params)| name == "agent.extension.signIn" && params["agent"] == "claude")
        .map(|(_, params)| params.clone())
        .unwrap();
    assert_eq!(claude["success"], true);
    // Connected over the network, it can be signed out again: Claude Code
    // does not say which servers hold a sign-in, so it is offered on those.
    let data = h.read("claude", None).await;
    let server = entry(&data, "mcp_servers");
    assert_eq!(server["status"], "connected");
    assert_eq!(
        server["management"]["actions"],
        json!(["sign_out", "remove"])
    );
    let result = h
        .call(
            "agent.extension.apply",
            h.operation(&data, "mcp_servers", "sign_out"),
        )
        .await;
    assert_eq!(result["status"], "confirmed");
    assert_eq!(
        entry(&result["inventory"], "mcp_servers")["status"],
        "needs-auth"
    );
    let mutations: Vec<_> = h
        .mutations()
        .into_iter()
        .map(|row| row["mutation"].clone())
        .collect();
    assert_eq!(
        mutations,
        json!([
            "mcp-oauth-login",
            "mcp-logout",
            "mcp-authenticate",
            "mcp-clear-auth"
        ])
        .as_array()
        .unwrap()
        .clone()
    );
    h.stop().await;
}

#[tokio::test]
async fn a_sign_in_the_browser_never_finishes_reports_it_was_not_completed() {
    let h = Harness::new("mcp-oauth-fails").await;
    let data = h.read("codex", None).await;
    let result = h
        .call(
            "agent.extension.apply",
            h.operation(&data, "mcp_servers", "sign_in"),
        )
        .await;
    assert_eq!(result["status"], "accepted");
    let note = h.notification("agent.extension.signIn").await;
    assert_eq!(note["success"], false);
    assert_eq!(
        entry(&h.read("codex", None).await, "mcp_servers")["status"],
        "needs-auth"
    );
    h.stop().await;
}

#[tokio::test]
async fn an_open_claude_conversation_signs_in_to_its_server_itself() {
    let h = Harness::new("mcp-oauth").await;
    let session = h
        .call(
            "session.create",
            json!({"agent":"claude","workspacePath":h.root.path(),"transport":"native"}),
        )
        .await["snapshot"]["sessionId"]
        .clone();
    let data = h.read("claude", Some(&session)).await;
    let server = entry(&data, "mcp_servers");
    assert_eq!(server["status"], "needs-auth");
    // Reconnecting would only ask again: signing in comes first.
    assert_eq!(
        server["management"]["actions"],
        json!(["sign_in", "disable", "remove"])
    );
    let result = h
        .call(
            "agent.extension.apply",
            h.operation(&data, "mcp_servers", "sign_in"),
        )
        .await;
    assert_eq!(result["status"], "accepted");
    assert_eq!(result["effect"], "conversation");
    let note = h.notification("agent.extension.signIn").await;
    assert_eq!(note["sessionId"], session);
    assert_eq!(note["success"], true);
    let data = h.read("claude", Some(&session)).await;
    let server = entry(&data, "mcp_servers");
    assert_eq!(server["status"], "connected");
    assert_eq!(
        server["management"]["actions"],
        json!(["disable", "reconnect", "sign_out", "remove"])
    );
    // Signed out in the conversation, by its own process.
    let result = h
        .call(
            "agent.extension.apply",
            h.operation(&data, "mcp_servers", "sign_out"),
        )
        .await;
    assert_eq!(result["status"], "confirmed");
    assert_eq!(
        entry(&result["inventory"], "mcp_servers")["status"],
        "needs-auth"
    );
    h.stop().await;
}

#[tokio::test]
async fn a_connected_servers_tools_are_listed_by_name_and_first_line() {
    let h = Harness::new("").await;
    // Claude Code reports a connected server's tools, open conversation or not.
    let data = h.read("claude", None).await;
    assert_eq!(
        entry(&data, "mcp_servers")["tools"],
        json!([{"name":"echo","description":"Echo the text back"}])
    );
    // Codex: an open conversation's thread has them; nothing is started to
    // list them otherwise.
    assert!(
        entry(&h.read("codex", None).await, "mcp_servers")
            .get("tools")
            .is_none()
    );
    let session = h
        .call(
            "session.create",
            json!({"agent":"codex","workspacePath":h.root.path(),"transport":"native"}),
        )
        .await["snapshot"]["sessionId"]
        .clone();
    let data = h.read("codex", Some(&session)).await;
    assert_eq!(
        entry(&data, "mcp_servers")["tools"],
        json!([{"name":"echo","description":"Echo the text back"}])
    );
    let asked: Vec<Value> = std::fs::read_to_string(h.root.path().join("calls.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter_map(|row| row.get("status-list").cloned())
        .collect();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["threadId"], "fixture-native");
    assert_eq!(asked[0]["detail"], "toolsAndAuthOnly");
    h.stop().await;
}

#[tokio::test]
async fn codex_hooks_are_trusted_and_switched_and_claude_codes_are_listed() {
    let h = Harness::new("").await;
    let data = h.read("codex", None).await;
    let hook = entry(&data, "hooks");
    assert_eq!(hook["name"], "preToolUse");
    assert_eq!(hook["description"], "Bash · echo checked");
    // Codex runs only a trusted hook: trusting it comes first.
    assert_eq!(hook["status"], "untrusted");
    assert_eq!(hook["management"]["actions"], json!(["trust", "disable"]));
    let mut data = data;
    for (action, status) in [
        ("trust", "enabled"),
        ("disable", "disabled"),
        ("enable", "enabled"),
    ] {
        let result = h
            .call("agent.extension.apply", h.operation(&data, "hooks", action))
            .await;
        assert_eq!(result["status"], "confirmed", "{action}");
        assert_eq!(
            entry(&result["inventory"], "hooks")["status"],
            status,
            "{action}"
        );
        data = result["inventory"].clone();
    }
    // Claude Code's are listed, each with its settings file, and only listed.
    let data = h.read("claude", None).await;
    let hook = entry(&data, "hooks");
    assert_eq!(
        (&hook["name"], &hook["description"], &hook["scope"]),
        (
            &json!("PreToolUse"),
            &json!("Bash · lint.sh"),
            &json!("user")
        )
    );
    assert!(hook.get("management").is_none());
    let mutations: Vec<_> = h
        .mutations()
        .into_iter()
        .map(|row| row["mutation"].clone())
        .collect();
    assert_eq!(
        mutations,
        [
            json!("hook-trust"),
            json!("hook-enabled"),
            json!("hook-enabled")
        ]
    );
    h.stop().await;
}

#[tokio::test]
async fn muse_code_uninstalls_a_skill_it_installed_and_says_why_it_refuses_others() {
    let h = Harness::new("").await;
    let data = h.read("muse", None).await;
    let skill = entry(&data, "skills");
    assert_eq!(skill["scope"], "user");
    assert_eq!(
        skill["management"]["actions"],
        json!(["disable", "user_invocable_only", "remove"])
    );
    let result = h
        .call(
            "agent.extension.apply",
            h.operation(&data, "skills", "remove"),
        )
        .await;
    assert_eq!(result["status"], "confirmed");
    assert!(
        section(&result["inventory"], "skills")["entries"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    h.stop().await;
    // One placed by hand is Muse Code's to refuse, and the page says why.
    let h = Harness::new("muse-hand-placed").await;
    let data = h.read("muse", None).await;
    let error = h
        .rpc
        .call(
            "agent.extension.apply",
            h.operation(&data, "skills", "remove"),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("removes only the skills it installed"),
        "{error}"
    );
    assert!(!error.contains("PRIVATE_SENTINEL"));
    h.stop().await;
}

/// Antigravity installs from a folder through its desktop server
/// (`antigravity_server_extensions`) and Muse Code through its CLI, below. No
/// other Agent is offered a folder, or takes one.
#[tokio::test]
async fn a_plugin_folder_is_taken_only_by_the_agents_that_install_from_one() {
    let h = Harness::new("").await;
    let folder = h.root.path().join("my-plugin");
    for agent in ["codex", "claude", "grok"] {
        assert!(h.read(agent, None).await.get("pluginFolder").is_none());
        assert!(
            h.rpc
                .call(
                    "agent.plugin.installFolder",
                    json!({"agent":agent,"workspacePath":h.root.path(),"folder":folder}),
                )
                .await
                .is_err(),
            "{agent}"
        );
    }
    assert!(
        h.mutations()
            .iter()
            .all(|row| row["mutation"] != "plugin-install-folder")
    );
    h.stop().await;
}

/// Muse Code's plugins through its own CLI (1.4.2): a marketplace named from
/// its source, a plugin installed from the catalog and from a folder,
/// switched, updated and removed, and the hook it brings reviewed before
/// Muse Code runs it.
#[tokio::test]
async fn muse_code_plugins_are_installed_switched_and_their_hooks_reviewed() {
    let h = Harness::new("").await;
    let with = |extra: Value| {
        let mut params = json!({"agent": "muse", "workspacePath": h.root.path()});
        params
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        params
    };
    let hook = |data: &Value| section(data, "hooks")["entries"][0].clone();
    let actions = |entry: &Value| entry["management"]["actions"].clone();

    // Nothing installed and no marketplace: an empty page with both ways in.
    let data = h.read("muse", None).await;
    for kind in ["plugins", "hooks"] {
        assert_eq!(section(&data, kind)["status"], "ready", "{data}");
        assert_eq!(section(&data, kind)["entries"], json!([]));
    }
    assert_eq!(data["pluginCatalog"], true);
    assert_eq!(data["pluginFolder"], true);
    let catalog = h.catalog("muse", None).await;
    assert_eq!(catalog["status"], "ready", "{catalog}");
    assert_eq!(catalog["total"], 0);
    assert_eq!(catalog["marketplaces"], json!([]));

    // A marketplace, under a name made from its source.
    let added = h
        .call(
            "agent.plugin.marketplace",
            with(json!({"change": {"type": "add", "source": "/markets/Team Fixture/"}})),
        )
        .await;
    assert_eq!(added["status"], "confirmed", "{added}");
    let catalog = h.catalog("muse", None).await;
    assert_eq!(
        catalog["marketplaces"],
        json!([{"name": "team-fixture", "source": "/markets/team-fixture", "removable": true, "removalUninstalls": false}])
    );
    assert_eq!(catalog["plugins"][0]["id"], "extra@team-fixture");
    assert_eq!(catalog["plugins"][0]["installed"], false);
    // The same source again is Muse Code's to refuse, not replaced.
    assert!(
        h.rpc
            .call(
                "agent.plugin.marketplace",
                with(json!({"change": {"type": "add", "source": "/elsewhere/team-fixture"}})),
            )
            .await
            .is_err()
    );

    // Installed from the catalog: on, with its hook waiting for a review.
    let installed = h
        .call(
            "agent.plugin.install",
            with(json!({"plugin": "extra@team-fixture"})),
        )
        .await;
    assert_eq!(installed["status"], "confirmed", "{installed}");
    let plugin = plugin_named(&installed["inventory"], "extra").unwrap();
    assert_eq!(plugin["status"], "enabled");
    assert_eq!(plugin["version"], "1.0.0");
    assert_eq!(actions(plugin), json!(["disable", "update", "remove"]));
    let waiting = hook(&installed["inventory"]);
    assert_eq!(waiting["name"], "PreToolUse");
    assert_eq!(waiting["description"], "extra · Bash · echo checked");
    assert_eq!(waiting["status"], "untrusted");
    assert_eq!(actions(&waiting), json!(["trust"]));
    assert_eq!(
        h.catalog("muse", None).await["plugins"][0]["installed"],
        true
    );

    // Reviewed, it runs; it is then switched like any other.
    let apply = |kind: &'static str, action: &'static str, entry: Value| {
        h.call(
            "agent.extension.apply",
            with(json!({"kind": kind, "action": action, "reference": entry["management"]["reference"]})),
        )
    };
    let trusted = apply("hooks", "trust", waiting.clone()).await;
    assert_eq!(trusted["status"], "confirmed", "{trusted}");
    let running = hook(&trusted["inventory"]);
    assert_eq!(running["status"], "enabled");
    assert_eq!(actions(&running), json!(["disable"]));
    let rejected = apply("hooks", "disable", running).await;
    assert_eq!(rejected["status"], "confirmed", "{rejected}");
    let stopped = hook(&rejected["inventory"]);
    assert_eq!(stopped["status"], "disabled");
    assert_eq!(actions(&stopped), json!(["enable"]));

    // The plugin off: its hook is off with it, and not decided meanwhile.
    let off = apply("plugins", "disable", plugin.clone()).await;
    assert_eq!(off["status"], "confirmed", "{off}");
    let plugin = plugin_named(&off["inventory"], "extra").unwrap().clone();
    assert_eq!(plugin["status"], "disabled");
    assert_eq!(actions(&plugin), json!(["enable", "update", "remove"]));
    assert_eq!(hook(&off["inventory"])["status"], "disabled");
    assert!(hook(&off["inventory"]).get("management").is_none());
    let updated = apply("plugins", "update", plugin.clone()).await;
    assert_eq!(updated["status"], "accepted", "{updated}");
    let removed = apply("plugins", "remove", plugin).await;
    assert_eq!(removed["status"], "confirmed", "{removed}");
    assert_eq!(
        section(&removed["inventory"], "plugins")["entries"],
        json!([])
    );
    assert_eq!(
        section(&removed["inventory"], "hooks")["entries"],
        json!([])
    );

    // From a folder: one without a manifest is refused in words that say what
    // it needs, and one with is installed under its folder's name.
    let refusal = h
        .rpc
        .call(
            "agent.plugin.installFolder",
            with(json!({"folder": "/home/me/no-manifest"})),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(refusal.contains("needs one plugin manifest"), "{refusal}");
    assert!(!refusal.contains("PRIVATE_SENTINEL"));
    let from_folder = h
        .call(
            "agent.plugin.installFolder",
            with(json!({"folder": "/home/me/hello-plugin"})),
        )
        .await;
    assert_eq!(from_folder["status"], "confirmed", "{from_folder}");
    assert!(plugin_named(&from_folder["inventory"], "hello-plugin").is_some());

    // The marketplace goes; what was installed from a folder stays.
    let gone = h
        .call(
            "agent.plugin.marketplace",
            with(json!({"change": {"type": "remove", "name": "team-fixture"}})),
        )
        .await;
    assert_eq!(gone["status"], "confirmed", "{gone}");
    assert!(plugin_named(&gone["inventory"], "hello-plugin").is_some());
    assert_eq!(h.catalog("muse", None).await["marketplaces"], json!([]));

    // Exactly these changes were made, each once, and none of Muse Code's
    // paths or words came back.
    let made: Vec<String> = h
        .mutations()
        .iter()
        .map(|call| {
            let what: Vec<&str> = ["name", "id", "source"]
                .iter()
                .filter_map(|key| call[*key].as_str())
                .collect();
            format!("{} {}", call["mutation"].as_str().unwrap(), what.join(" "))
        })
        .collect();
    assert_eq!(
        made,
        [
            "marketplace-add team-fixture /markets/Team Fixture/",
            "marketplace-add team-fixture /elsewhere/team-fixture",
            "plugin-install extra@team-fixture",
            "hook-approve plugin:extra:hook:hook-b7c8",
            "hook-reject plugin:extra:hook:hook-b7c8",
            "plugin-disable extra",
            "plugin-update extra",
            "plugin-remove extra",
            "plugin-install /home/me/no-manifest",
            "plugin-install /home/me/hello-plugin",
            "marketplace-remove team-fixture",
        ]
    );
    for answer in [
        &added,
        &installed,
        &trusted,
        &off,
        &removed,
        &from_folder,
        &gone,
    ] {
        assert!(!answer.to_string().contains("PRIVATE_SENTINEL"), "{answer}");
    }
    h.stop().await;
}

/// Muse Code skips a workspace's own skills where it does not trust the
/// workspace (1.4.2), and Synchord starts its conversations trusting theirs.
/// Found with the real CLI on 2026-10-06: a project's skill ran in a
/// conversation while the page left it out and counted a problem instead.
#[tokio::test]
async fn muse_code_lists_and_switches_a_workspace_s_own_skills_as_a_conversation_has_them() {
    let h = Harness::new("muse-project-skill").await;
    let project = |data: &Value| -> Value {
        section(data, "skills")["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["name"] == "house-style")
            .cloned()
            .expect("the workspace's own skill is listed")
    };
    let data = h.read("muse", None).await;
    assert_eq!(section(&data, "skills")["issueCount"], 0);
    assert_eq!(
        section(&data, "skills")["entries"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let skill = project(&data);
    assert_eq!(skill["scope"], "project");
    assert_eq!(skill["status"], "enabled");
    // Its switch is kept in the person's own settings, as Muse Code keeps it.
    assert_eq!(skill["management"]["scope"], "user");
    // Switched as it was listed, which Muse Code refuses for a workspace it
    // was not told to trust.
    let result = h
        .call(
            "agent.extension.apply",
            json!({"agent": "muse", "workspacePath": data["workspacePath"], "kind": "skills", "action": "disable",
                   "reference": skill["management"]["reference"]}),
        )
        .await;
    assert_eq!(result["status"], "confirmed");
    assert_eq!(project(&result["inventory"])["status"], "disabled");
    assert_eq!(
        h.mutations(),
        [json!({"agent": "muse", "mutation": "project-skill", "enabled": false})]
    );
    h.stop().await;
}

fn named_skill(data: &Value, name: &str) -> Value {
    section(data, "skills")["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == name)
        .cloned()
        .unwrap()
}

async fn live_muse(h: &Harness, workspace: &std::path::Path, mode: Option<&str>) -> Value {
    let mut params = json!({"agent":"muse","workspacePath":workspace,"transport":"msp"});
    if let Some(mode) = mode {
        params["permissionMode"] = json!(mode);
    }
    h.call("session.create", params).await["snapshot"]["sessionId"].clone()
}

/// A skill Muse flips on a live conversation's host (`skill/setActivation`,
/// 1.4.4): no `muse skills enable/disable` shell runs for one.
#[tokio::test]
async fn muse_code_switches_a_user_skill_on_its_live_hosts_session() {
    let h = Harness::new_with("", include_str!("fixtures/muse-skills-serve.py")).await;
    // Sandboxed, so untrusted: a user skill flips on the host anyway.
    let session = live_muse(&h, h.root.path(), Some("allowAll")).await;
    let data = h.read("muse", Some(&session)).await;
    assert_eq!(named_skill(&data, "uskill")["status"], "enabled");
    let switch = |data: &Value, action: &str| {
        json!({"agent":"muse","workspacePath":data["workspacePath"],"sessionId":session,
               "kind":"skills","action":action,
               "reference":named_skill(data, "uskill")["management"]["reference"]})
    };
    let result = h
        .call("agent.extension.apply", switch(&data, "disable"))
        .await;
    assert_eq!(result["status"], "confirmed");
    assert_eq!(
        named_skill(&result["inventory"], "uskill")["status"],
        "disabled"
    );
    let sent = h.serve_calls("skill/setActivation");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["params"]["selector"], "uskill");
    assert_eq!(sent[0]["params"]["scope"], "user");
    assert_eq!(sent[0]["params"]["activation"], "off");
    assert!(h.mutations().is_empty());
    let result = h
        .call(
            "agent.extension.apply",
            switch(&result["inventory"], "enable"),
        )
        .await;
    assert_eq!(result["status"], "confirmed");
    assert_eq!(
        named_skill(&result["inventory"], "uskill")["status"],
        "enabled"
    );
    assert_eq!(h.serve_calls("skill/setActivation").len(), 2);
    assert!(h.mutations().is_empty());
    h.stop().await;
}

/// A skill's middle state through the same live route
/// (`skill/setActivation` `userInvocableOnly`, 1.4.4): no shell runs,
/// and on stays the way out.
#[tokio::test]
async fn muse_code_switches_a_user_skill_to_user_invocable_only_on_its_live_host() {
    let h = Harness::new_with("", include_str!("fixtures/muse-skills-serve.py")).await;
    let session = live_muse(&h, h.root.path(), Some("allowAll")).await;
    let data = h.read("muse", Some(&session)).await;
    assert_eq!(
        named_skill(&data, "uskill")["management"]["actions"],
        json!(["disable", "user_invocable_only", "remove"])
    );
    let switch = |data: &Value, action: &str| {
        json!({"agent":"muse","workspacePath":data["workspacePath"],"sessionId":session,
               "kind":"skills","action":action,
               "reference":named_skill(data, "uskill")["management"]["reference"]})
    };
    let result = h
        .call(
            "agent.extension.apply",
            switch(&data, "user_invocable_only"),
        )
        .await;
    assert_eq!(result["status"], "confirmed");
    assert_eq!(
        named_skill(&result["inventory"], "uskill")["status"],
        "user_only"
    );
    let sent = h.serve_calls("skill/setActivation");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["params"]["selector"], "uskill");
    assert_eq!(sent[0]["params"]["scope"], "user");
    assert_eq!(sent[0]["params"]["activation"], "userInvocableOnly");
    assert!(h.mutations().is_empty());
    // From the middle state on and off stay the way out.
    assert_eq!(
        named_skill(&result["inventory"], "uskill")["management"]["actions"],
        json!(["enable", "disable", "remove"])
    );
    let result = h
        .call(
            "agent.extension.apply",
            switch(&result["inventory"], "enable"),
        )
        .await;
    assert_eq!(result["status"], "confirmed");
    assert_eq!(
        named_skill(&result["inventory"], "uskill")["status"],
        "enabled"
    );
    assert_eq!(h.serve_calls("skill/setActivation").len(), 2);
    assert!(h.mutations().is_empty());
    h.stop().await;
}

/// Without a live session the middle state keeps the shell
/// (`muse skills user-only`, 1.4.4), like on and off do.
#[tokio::test]
async fn muse_code_switches_a_skill_to_user_invocable_only_through_the_shell() {
    let h = Harness::new_with("", include_str!("fixtures/muse-skills-serve.py")).await;
    let data = h.read("muse", None).await;
    let result = h
        .call(
            "agent.extension.apply",
            json!({"agent":"muse","workspacePath":data["workspacePath"],
                   "kind":"skills","action":"user_invocable_only",
                   "reference":named_skill(&data, "uskill")["management"]["reference"]}),
        )
        .await;
    assert_eq!(result["status"], "confirmed");
    assert_eq!(
        named_skill(&result["inventory"], "uskill")["status"],
        "user_only"
    );
    assert!(h.serve_calls("skill/setActivation").is_empty());
    assert_eq!(
        h.mutations(),
        [
            json!({"agent":"muse","mutation":"skill-shell","id":"uskill","activation":"user-invocable-only"})
        ]
    );
    h.stop().await;
}

/// A project skill flips on the host only where that session is in its
/// workspace and trusts it (1.4.4). Otherwise the shell switches it.
#[tokio::test]
async fn muse_code_keeps_the_shell_for_a_project_skill_its_session_cannot_flip() {
    let h = Harness::new_with("", include_str!("fixtures/muse-skills-serve.py")).await;
    // Sandboxed, so untrusted: the shell switches it.
    let session = live_muse(&h, h.root.path(), Some("allowAll")).await;
    let data = h.read("muse", Some(&session)).await;
    let result = h
        .call(
            "agent.extension.apply",
            json!({"agent":"muse","workspacePath":data["workspacePath"],"sessionId":session,
                   "kind":"skills","action":"disable",
                   "reference":named_skill(&data, "house-style")["management"]["reference"]}),
        )
        .await;
    assert_eq!(result["status"], "confirmed");
    assert_eq!(
        named_skill(&result["inventory"], "house-style")["status"],
        "disabled"
    );
    assert!(h.serve_calls("skill/setActivation").is_empty());
    assert_eq!(
        h.mutations(),
        [json!({"agent":"muse","mutation":"skill-shell","id":"house-style","enabled":false})]
    );
    // A session in another workspace never reaches the switch: the call
    // names no workspace, and this refusal is what keeps it honest.
    let other = h.root.path().join("other");
    std::fs::create_dir(&other).unwrap();
    let session = live_muse(&h, &other, None).await;
    let data = h.read("muse", None).await;
    let refused = timeout(
        Duration::from_secs(20),
        h.rpc.call(
            "agent.extension.apply",
            json!({"agent":"muse","workspacePath":h.root.path(),"sessionId":session,
                   "kind":"skills","action":"enable",
                   "reference":named_skill(&data, "house-style")["management"]["reference"]}),
        ),
    )
    .await
    .unwrap()
    .unwrap_err()
    .to_string();
    assert!(refused.contains("does not match"), "{refused}");
    assert!(h.serve_calls("skill/setActivation").is_empty());
    assert_eq!(h.mutations().len(), 1);
    h.stop().await;
}

#[tokio::test]
async fn muse_code_flips_a_project_skill_on_a_trusting_session_in_its_workspace() {
    let h = Harness::new_with("", include_str!("fixtures/muse-skills-serve.py")).await;
    let session = live_muse(&h, h.root.path(), None).await;
    let data = h.read("muse", Some(&session)).await;
    let result = h
        .call(
            "agent.extension.apply",
            json!({"agent":"muse","workspacePath":data["workspacePath"],"sessionId":session,
                   "kind":"skills","action":"disable",
                   "reference":named_skill(&data, "house-style")["management"]["reference"]}),
        )
        .await;
    assert_eq!(result["status"], "confirmed");
    let sent = h.serve_calls("skill/setActivation");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["params"]["selector"], "house-style");
    assert_eq!(sent[0]["params"]["scope"], "project");
    assert_eq!(sent[0]["params"]["activation"], "off");
    assert!(h.mutations().is_empty());
    h.stop().await;
}

/// Muse Code's settings as the harness's agentd reads them.
fn muse_settings(h: &Harness) -> std::path::PathBuf {
    h.root.path().join(".config/muse/settings.json")
}
fn write_muse_settings(h: &Harness, value: &Value) {
    let path = muse_settings(h);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, serde_json::to_string(value).unwrap()).unwrap();
}
fn read_muse_settings(h: &Harness) -> Value {
    serde_json::from_str(&std::fs::read_to_string(muse_settings(h)).unwrap()).unwrap()
}
fn named_entry<'a>(data: &'a Value, name: &str) -> &'a Value {
    section(data, "mcp_servers")["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == name)
        .unwrap()
}
fn operation_on(data: &Value, name: &str, action: &str) -> Value {
    json!({"agent":"muse","workspacePath":data["workspacePath"],"kind":"mcp_servers","action":action,"reference":named_entry(data, name)["management"]["reference"]})
}

#[tokio::test]
async fn muse_code_servers_are_kept_in_its_settings_and_signed_in_with_its_cli() {
    let h = Harness::new("").await;
    write_muse_settings(
        &h,
        &json!({"schema_version": 1, "skills": {"activation": {"user": {"x": "off"}}},
        "mcpServers": {
            "remote": {"type": "streamable-http", "url": "https://PRIVATE_SENTINEL.invalid/mcp", "mode": "optional", "extra": [1, 2]},
            "keyed": {"url": "https://example.invalid/mcp", "headers": {"Authorization": "Bearer PRIVATE_SENTINEL"}},
            "local": {"command": "PRIVATE_SENTINEL", "env": {"TOKEN": "PRIVATE_SENTINEL"}, "enabled": false}
        }}),
    );
    let data = h.read("muse", None).await;
    assert!(!data.to_string().contains("PRIVATE_SENTINEL"), "{data}");
    assert_eq!(data["mcpAdd"], json!({"scopes": ["user"], "headers": true}));
    let actions =
        |data: &Value, name: &str| named_entry(data, name)["management"]["actions"].clone();
    // Only a URL server without its own Authorization header signs in; Muse
    // Code does not say whether it holds a sign-in, so signing out is kept.
    assert_eq!(
        actions(&data, "remote"),
        json!(["disable", "sign_in", "sign_out", "remove"])
    );
    assert_eq!(actions(&data, "keyed"), json!(["disable", "remove"]));
    assert_eq!(actions(&data, "local"), json!(["enable", "remove"]));

    // Switched in the file, keeping everything else in it.
    let result = h
        .call(
            "agent.extension.apply",
            operation_on(&data, "remote", "disable"),
        )
        .await;
    assert_eq!(result["status"], "confirmed");
    assert_eq!(result["effect"], "configuration");
    assert_eq!(
        named_entry(&result["inventory"], "remote")["status"],
        "disabled"
    );
    let settings = read_muse_settings(&h);
    assert_eq!(settings["mcpServers"]["remote"]["enabled"], false);
    assert_eq!(settings["mcpServers"]["remote"]["extra"], json!([1, 2]));
    assert_eq!(settings["skills"]["activation"]["user"]["x"], "off");
    assert_eq!(settings["schema_version"], 1);
    let result = h
        .call(
            "agent.extension.apply",
            operation_on(&result["inventory"], "remote", "enable"),
        )
        .await;
    assert_eq!(result["status"], "confirmed");

    // Signed in by Muse Code's CLI, which says where and then that it has.
    let data = result["inventory"].clone();
    let result = h
        .call(
            "agent.extension.apply",
            operation_on(&data, "remote", "sign_in"),
        )
        .await;
    assert_eq!(result["status"], "accepted");
    assert_eq!(
        result["authorizationUrl"],
        "http://127.0.0.1:9/authorize?state=fixture"
    );
    let note = h.notification("agent.extension.signIn").await;
    assert_eq!(
        (&note["agent"], &note["name"], &note["success"]),
        (&json!("muse"), &json!("remote"), &json!(true))
    );
    let result = h
        .call(
            "agent.extension.apply",
            operation_on(&data, "remote", "sign_out"),
        )
        .await;
    assert_eq!(result["status"], "confirmed");
    // With none left, signing out again still leaves none.
    let result = h
        .call(
            "agent.extension.apply",
            operation_on(&data, "remote", "sign_out"),
        )
        .await;
    assert_eq!(result["status"], "confirmed");

    // Added as Muse Code documents a server, then removed again.
    let server = json!({"type":"stdio","command":"npx","args":["-y","server"],"env":[{"name":"TOKEN","value":"PRIVATE_SENTINEL"}]});
    let result = h
        .call(
            "agent.mcp.add",
            json!({"agent":"muse","workspacePath":h.root.path(),"name":"added","server":server,"scope":"user"}),
        )
        .await;
    assert_eq!(result["status"], "confirmed");
    assert!(!result.to_string().contains("PRIVATE_SENTINEL"));
    assert_eq!(
        read_muse_settings(&h)["mcpServers"]["added"],
        json!({"type":"stdio","command":"npx","args":["-y","server"],"env":{"TOKEN":"PRIVATE_SENTINEL"},"mode":"optional"})
    );
    let error = h
        .rpc
        .call(
            "agent.mcp.add",
            json!({"agent":"muse","workspacePath":h.root.path(),"name":"added","server":server,"scope":"user"}),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("already configured"), "{error}");
    let result = h
        .call(
            "agent.extension.apply",
            operation_on(&result["inventory"], "added", "remove"),
        )
        .await;
    assert_eq!(result["status"], "confirmed");
    assert!(read_muse_settings(&h)["mcpServers"].get("added").is_none());
    let calls: Vec<Value> = h
        .mutations()
        .into_iter()
        .map(|row| row["mutation"].clone())
        .collect();
    assert_eq!(
        calls,
        [json!("mcp-login"), json!("mcp-logout"), json!("mcp-logout")]
    );
    h.stop().await;
}

#[tokio::test]
async fn muse_code_settings_are_changed_only_as_muse_code_would_read_them() {
    let h = Harness::new("").await;
    // No settings yet: an added server starts them.
    assert!(
        section(&h.read("muse", None).await, "mcp_servers")["entries"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let server = json!({"type":"http","url":"https://example.invalid/mcp","headers":[]});
    let result = h
        .call(
            "agent.mcp.add",
            json!({"agent":"muse","workspacePath":h.root.path(),"name":"first","server":server,"scope":"user"}),
        )
        .await;
    assert_eq!(result["status"], "confirmed");
    assert_eq!(
        read_muse_settings(&h),
        json!({"schema_version": 1, "mcpServers": {"first": {"type": "streamable-http", "url": "https://example.invalid/mcp", "mode": "optional"}}})
    );

    // The older key is read, and renamed by the next change.
    write_muse_settings(
        &h,
        &json!({"mcp_servers": {"old": {"url": "https://example.invalid/mcp"}}}),
    );
    let data = h.read("muse", None).await;
    let result = h
        .call(
            "agent.extension.apply",
            operation_on(&data, "old", "disable"),
        )
        .await;
    assert_eq!(result["status"], "confirmed");
    assert_eq!(
        read_muse_settings(&h),
        json!({"mcpServers": {"old": {"url": "https://example.invalid/mcp", "enabled": false}}})
    );

    // Both keys: Muse Code loads neither, so nothing is offered or written.
    let both = json!({"mcpServers": {"a": {"url": "https://example.invalid/a"}}, "mcp_servers": {"b": {"url": "https://example.invalid/b"}}});
    write_muse_settings(&h, &both);
    let data = h.read("muse", None).await;
    let servers = section(&data, "mcp_servers");
    assert!(
        servers["detail"]
            .as_str()
            .unwrap()
            .contains("loads neither")
    );
    assert!(named_entry(&data, "a").get("management").is_none());
    let error = h
        .rpc
        .call(
            "agent.mcp.add",
            json!({"agent":"muse","workspacePath":h.root.path(),"name":"c","server":server,"scope":"user"}),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("loads neither"), "{error}");
    assert_eq!(read_muse_settings(&h), both);

    // A settings file linked from elsewhere stays linked.
    let kept = h.root.path().join("dotfiles-settings.json");
    std::fs::write(
        &kept,
        r#"{"mcpServers": {"linked": {"url": "https://example.invalid/mcp"}}}"#,
    )
    .unwrap();
    std::fs::remove_file(muse_settings(&h)).unwrap();
    std::os::unix::fs::symlink(&kept, muse_settings(&h)).unwrap();
    let data = h.read("muse", None).await;
    let result = h
        .call(
            "agent.extension.apply",
            operation_on(&data, "linked", "disable"),
        )
        .await;
    assert_eq!(result["status"], "confirmed");
    assert!(
        std::fs::symlink_metadata(muse_settings(&h))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    let kept: Value = serde_json::from_str(&std::fs::read_to_string(&kept).unwrap()).unwrap();
    assert_eq!(kept["mcpServers"]["linked"]["enabled"], false);

    // While Muse Code holds its settings' lock, nothing is written.
    use fs2::FileExt;
    let lock =
        std::fs::File::create(muse_settings(&h).with_file_name(".settings.json.lock")).unwrap();
    lock.lock_exclusive().unwrap();
    let data = h.read("muse", None).await;
    let error = h
        .rpc
        .call(
            "agent.extension.apply",
            operation_on(&data, "linked", "enable"),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("changing its settings"), "{error}");
    lock.unlock().unwrap();
    let result = h
        .call(
            "agent.extension.apply",
            operation_on(&data, "linked", "enable"),
        )
        .await;
    assert_eq!(result["status"], "confirmed");

    // Settings Muse Code could not read either are not replaced.
    std::fs::remove_file(muse_settings(&h)).unwrap();
    std::fs::write(muse_settings(&h), "{ not json").unwrap();
    let data = h.read("muse", None).await;
    assert_eq!(section(&data, "mcp_servers")["status"], "error");
    let error = h
        .rpc
        .call(
            "agent.mcp.add",
            json!({"agent":"muse","workspacePath":h.root.path(),"name":"c","server":server,"scope":"user"}),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(!error.is_empty());
    assert_eq!(
        std::fs::read_to_string(muse_settings(&h)).unwrap(),
        "{ not json"
    );
    h.stop().await;
}

#[tokio::test]
async fn a_muse_code_sign_in_the_browser_refuses_is_reported_as_not_completed() {
    let h = Harness::new("muse-login-denied").await;
    write_muse_settings(
        &h,
        &json!({"mcpServers": {"remote": {"url": "https://example.invalid/mcp"}}}),
    );
    let data = h.read("muse", None).await;
    let result = h
        .call(
            "agent.extension.apply",
            operation_on(&data, "remote", "sign_in"),
        )
        .await;
    assert_eq!(result["status"], "accepted");
    let note = h.notification("agent.extension.signIn").await;
    assert_eq!(note["success"], false);
    h.stop().await;
}

#[tokio::test]
async fn codex_apps_are_listed_with_their_tools_and_switched() {
    let h = Harness::new("").await;
    let data = h.read("codex", None).await;
    let app = entry(&data, "apps");
    // Named and described by `app/read`; its page stays out of the listing.
    assert_eq!(app["name"], "Fixture Mail");
    assert_eq!(app["description"], "Find emails.");
    assert_eq!(app["status"], "enabled");
    assert_eq!(
        app["tools"],
        json!([{"name":"search_emails","description":"Search the inbox."}])
    );
    assert_eq!(app["management"]["actions"], json!(["disable"]));
    assert!(!data.to_string().contains("PRIVATE_SENTINEL"));
    let result = h
        .call(
            "agent.extension.apply",
            h.operation(&data, "apps", "disable"),
        )
        .await;
    assert_eq!(result["status"], "confirmed");
    assert_eq!(result["effect"], "configuration");
    assert_eq!(entry(&result["inventory"], "apps")["status"], "disabled");
    h.stop().await;
}

#[tokio::test]
async fn grok_build_hooks_are_listed_from_its_cli() {
    let h = Harness::new("").await;
    let grok = entry(&h.read("grok", None).await, "hooks").clone();
    assert_eq!(
        (&grok["name"], &grok["description"], &grok["scope"]),
        (
            &json!("pre_tool_use"),
            &json!("Bash · echo checked"),
            &json!("user")
        )
    );
    assert!(grok.get("management").is_none());
    h.stop().await;
    // A folder Grok Build does not trust yet: its project hooks are neither
    // run nor listed, and the page says so.
    let h = Harness::new("grok-untrusted").await;
    let data = h.read("grok", None).await;
    assert!(
        section(&data, "hooks")["detail"]
            .as_str()
            .unwrap()
            .contains("asks whether to trust it")
    );
    assert!(!data.to_string().contains("PRIVATE_SENTINEL"));
    h.stop().await;
}
