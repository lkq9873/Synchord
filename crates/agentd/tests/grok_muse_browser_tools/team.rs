use super::*;

fn server_names(open: &Value) -> Vec<&str> {
    match &open["servers"] {
        Value::Array(servers) => servers
            .iter()
            .map(|server| server["name"].as_str().unwrap())
            .collect(),
        Value::Object(servers) => servers.keys().map(String::as_str).collect(),
        other => panic!("unexpected server list {other}"),
    }
}

fn team_settings(enabled: bool) -> Value {
    json!({"enabled": enabled, "members": [{"agent": "codex", "model": "fixture"}],
           "worktrees": false, "minutesPerHead": 7})
}

async fn exercise_team_mcp(agent: &str, fixture: &str, transport: &str, reopened: &str) {
    // On Grok the browser and the team must coexist. On Muse, the team alone
    // must request session MCP when the desktop offers no tools.
    let browser = agent == "grok";
    let mut h = Harness::new(agent, fixture, browser).await;
    let opens = format!("{agent}-browser-sessions.jsonl");
    let calls = format!("{agent}-browser-calls.jsonl");
    let idle = format!("{agent}-team-idle.jsonl");
    let params = json!({"workspacePath": h.root.path(), "agent": agent, "transport": transport});
    let mut lead_params = params.clone();
    lead_params["team"] = team_settings(true);
    let created = h.call_draining("session.create", lead_params).await;
    let lead = &created["snapshot"]["sessionId"];
    let opened = &h.rows(&opens)[0];
    let desktop_servers = if browser {
        vec!["synchord_browser"]
    } else {
        vec![]
    };
    let with_team = [desktop_servers.as_slice(), &["synchord_team"]].concat();
    assert_eq!(server_names(opened), with_team);

    if agent == "grok" {
        // A sibling is kept open on the same shared process during both
        // changes. Its session starts without the team server.
        h.call_draining("session.create", params).await;
        let sibling = &h.rows(&opens)[1];
        assert_eq!(sibling["pid"], opened["pid"]);
        assert_ne!(sibling["sessionId"], opened["sessionId"]);
        assert_eq!(server_names(sibling), desktop_servers);
    } else {
        assert_eq!(
            h.rows("muse-browser-hello.jsonl")[0]["asked"],
            json!(["userShell", "feedback", "sessionMcp"])
        );
    }

    let team = h
        .call_draining("team.get", json!({"sessionId": lead}))
        .await;
    assert_eq!(team["team"]["leadRoute"], "tool");
    assert!(team["team"].get("leadUnavailable").is_none(), "{team}");
    h.call_draining(
        "turn.start",
        json!({"sessionId": lead, "prompt": "List the team roster."}),
    )
    .await;
    h.until_shown(|_, done| done, |h| !h.rows(&calls).is_empty())
        .await;
    let call = &h.rows(&calls)[0];
    assert_eq!(call["tools"], json!(["synchord_team"]));
    assert_eq!(call["result"]["isError"], false, "{call}");
    let roster: Value =
        serde_json::from_str(call["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    // This team belongs to the lead. The sibling, and a port for any other
    // session, would return an empty roster and the team's default budget.
    assert_eq!(roster["enabled"], true, "{roster}");
    assert_eq!(roster["minutesPerHead"], 7, "{roster}");
    assert_eq!(
        roster["members"],
        json!([{"member": "codex-1", "agent": "codex", "model": "fixture"}])
    );

    h.call_draining(
        "session.update",
        json!({"sessionId": lead, "title": "Probe idle team"}),
    )
    .await;
    h.until_shown(|_, done| done, |h| h.rows(&idle).len() == 2)
        .await;
    for (check, phase) in h.rows(&idle).iter().zip(["open", "idle"]) {
        assert_eq!(check["phase"], phase);
        assert_eq!(check["tools"], json!(["synchord_team"]));
        assert_eq!(check["result"]["isError"], true, "{check}");
        assert_eq!(
            check["result"]["content"][0]["text"],
            "No active turn of this conversation owns this call."
        );
    }

    for enabled in [false, true] {
        let team = h
            .call_draining(
                "team.configure",
                json!({"sessionId": lead, "settings": team_settings(enabled)}),
            )
            .await;
        assert_eq!(team["team"]["settings"]["enabled"], enabled);
        assert_eq!(team["team"]["leadSessionId"], *lead);
        assert!(team["team"].get("leadUnavailable").is_none(), "{team}");
        let resumed = h.rows(&opens).pop().unwrap();
        assert_eq!(resumed["method"], reopened);
        assert_eq!(resumed["sessionId"], opened["sessionId"]);
        let expected = if enabled {
            &with_team
        } else {
            &desktop_servers
        };
        assert_eq!(&server_names(&resumed), expected);
        if agent == "grok" {
            assert_eq!(resumed["pid"], opened["pid"]);
        } else {
            assert_ne!(resumed["pid"], opened["pid"]);
        }
    }
    assert_eq!(h.rows(&opens).len(), if agent == "grok" { 4 } else { 3 });
    h.stop().await;
}

#[tokio::test]
async fn grok_team_mcp_follows_the_conversation_on_its_shared_process() {
    exercise_team_mcp(
        "grok",
        include_str!("../fixtures/grok-browser-tools.py"),
        "acp",
        "session/load",
    )
    .await;
}

#[tokio::test]
async fn muse_team_mcp_follows_the_conversation_to_a_new_host() {
    exercise_team_mcp(
        "muse",
        include_str!("../fixtures/muse-browser-tools.py"),
        "msp",
        "session/resume",
    )
    .await;
}

#[tokio::test]
async fn muse_says_when_the_host_did_not_grant_session_mcp() {
    let mut h = Harness::new(
        "muse",
        include_str!("../fixtures/muse-browser-tools.py"),
        false,
    )
    .await;
    std::fs::write(h.root.path().join("deny-session-mcp"), "").unwrap();
    let created = h
        .call_draining(
            "session.create",
            json!({"workspacePath": h.root.path(), "agent": "muse", "transport": "msp"}),
        )
        .await;
    let lead = &created["snapshot"]["sessionId"];
    let error = timeout(
        HANG,
        h.client.call(
            "team.configure",
            json!({"sessionId": lead, "settings": team_settings(true)}),
        ),
    )
    .await
    .unwrap()
    .unwrap_err();
    let team = h
        .call_draining("team.get", json!({"sessionId": lead}))
        .await;
    let unavailable = team["team"]["leadUnavailable"].as_str().unwrap();
    assert_eq!(
        unavailable,
        "Reopen this conversation in a Muse Code host that supports session MCP to load Synchord's team tool."
    );
    assert!(error.to_string().contains(unavailable), "{error}");
    assert_eq!(team["team"]["settings"]["enabled"], true);
    assert!(server_names(&h.rows("muse-browser-sessions.jsonl")[1]).is_empty());
    h.stop().await;
}
