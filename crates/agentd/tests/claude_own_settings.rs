//! Claude Code's own settings through production dispatch
//! (`session.claudeSettings.*`): the catalog, the values in effect for
//! the conversation's folder as the stand-in composes its three files,
//! and one key written at a time to the scope chosen. Sensitive keys
//! (`env`, `apiKeyHelper`, `permissions`) are never echoed or written.
//! Stand-in `claude`; no login, no model. Real writes were measured only
//! in an isolated HOME.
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
    print('2.1.300 (Claude Code)');sys.exit(0)
home=os.environ['HOME'];cwd=os.getcwd()
def load(p):
    try:return json.load(open(p))
    except:return {}
def settings_reply():
    user=load(home+'/.claude/settings.json');proj=load(cwd+'/.claude/settings.json');local=load(cwd+'/.claude/settings.local.json')
    eff={};eff.update(user);eff.update(proj);eff.update(local)
    return {'effective':eff,'sources':[{'source':'userSettings','settings':user},{'source':'projectSettings','settings':proj},{'source':'localSettings','settings':local}],'applied':{'model':'default','effort':'high'}}
def send(v):print(json.dumps(v),flush=True)
def control(rid,resp):send({'type':'control_response','response':{'subtype':'success','request_id':rid,'response':resp}})
models=[{'value':'default','displayName':'Opus','supportedEffortLevels':['low','high']}]
for line in sys.stdin:
    try:q=json.loads(line)
    except:continue
    if q.get('type')=='control_request':
        rid=q.get('request_id');sub=q.get('request',{}).get('subtype')
        if sub=='initialize':control(rid,{'models':models,'commands':[{'name':'config','description':'Set a setting by key','argumentHint':'key=value','aliases':['settings']}]})
        elif sub=='get_settings':control(rid,settings_reply())
        else:control(rid,{})
    elif q.get('type')=='user':
        send({'type':'result','subtype':'success','result':'done','is_error':False,'stop_reason':'end_turn'})
"#;

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
}

impl Harness {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let claude = root.path().join("claude");
        std::fs::write(&claude, CLAUDE).unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::create_dir_all(root.path().join(".claude")).unwrap();
        std::fs::write(
            root.path().join(".claude/settings.json"),
            "{\"model\": \"sonnet\", \"cleanupPeriodDays\": 14, \"env\": {\"TOKEN\": \"secret\"}, \"permissions\": {\"allow\": [\"Read\"]}}\n",
        )
        .unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_CLAUDE_PATH", &claude)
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

    async fn call(&self, method: &str, params: Value) -> Value {
        timeout(Duration::from_secs(15), self.client.call(method, params))
            .await
            .unwrap_or_else(|_| panic!("{method} timed out"))
            .unwrap_or_else(|error| panic!("{method} failed: {error}"))
    }

    async fn call_err(&self, method: &str, params: Value) -> String {
        timeout(Duration::from_secs(15), self.client.call(method, params))
            .await
            .expect("the call answers")
            .expect_err("the call is refused")
            .to_string()
    }

    async fn stop(mut self) {
        let _ = self.client.call("agentd.shutdown", json!({})).await;
        let _ = timeout(Duration::from_secs(5), self.child.wait()).await;
    }
}

#[tokio::test]
async fn claude_settings_are_read_and_written_one_key_at_a_time() {
    let h = Harness::new().await;
    let workspace = h.root.path().join("work");
    std::fs::create_dir_all(&workspace).unwrap();
    let created = h
        .call(
            "session.create",
            json!({"workspacePath":workspace,"agent":"claude","transport":"native"}),
        )
        .await;
    let session = created["snapshot"]["sessionId"].clone();
    // `/config` opens the settings editor surface now, not a refusal.
    let config = created["snapshot"]["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|command| command["name"] == "config")
        .expect("config is offered")
        .clone();
    assert_eq!(
        config["action"],
        json!({"type": "manage_agent_settings"}),
        "{config}"
    );

    let read = h
        .call("session.claudeSettings.read", json!({"sessionId":session}))
        .await;
    let keys = read["keys"].as_array().unwrap();
    let thinking = keys
        .iter()
        .find(|key| key["key"] == "showThinkingSummaries")
        .expect("the thinking key is catalogued");
    assert_eq!(thinking["kind"], "boolean");
    assert_eq!(thinking["defaultValue"], false);
    assert!(
        keys.iter()
            .all(|key| key["key"] != "env" && key["key"] != "permissions"),
        "sensitive keys are not offered"
    );
    // In effect for this folder, from the user's file; secrets stay out.
    assert_eq!(read["values"]["cleanupPeriodDays"], 14);
    assert_eq!(read["values"]["model"], "sonnet");
    assert!(read["values"].get("env").is_none(), "{read}");
    assert!(read["values"].get("permissions").is_none(), "{read}");
    assert!(
        read["sources"]
            .as_array()
            .unwrap()
            .iter()
            .all(|source| source["values"].get("env").is_none()),
        "{read}"
    );

    // One key, to the project scope: the file gains it, the rest is kept,
    // and the answer says what was in effect before and after.
    let written = h
        .call(
            "session.claudeSettings.set",
            json!({"sessionId":session,"key":"cleanupPeriodDays","scope":"project","value":7}),
        )
        .await;
    assert_eq!(written["previousEffective"], 14);
    assert_eq!(written["effective"], 7);
    let project: Value = serde_json::from_str(
        &std::fs::read_to_string(workspace.join(".claude/settings.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(project, json!({"cleanupPeriodDays": 7}));

    // The user scope writes the user's file, leaving the project value.
    let written = h
        .call(
            "session.claudeSettings.set",
            json!({"sessionId":session,"key":"cleanupPeriodDays","scope":"user","value":21}),
        )
        .await;
    assert_eq!(written["effective"], 7, "project still wins: {written}");
    let user: Value = serde_json::from_str(
        &std::fs::read_to_string(h.root.path().join(".claude/settings.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(user["cleanupPeriodDays"], 21);
    assert_eq!(user["model"], "sonnet", "the rest of the file is kept");

    // Removing the project key falls back to the user's value.
    let written = h
        .call(
            "session.claudeSettings.set",
            json!({"sessionId":session,"key":"cleanupPeriodDays","scope":"project","value":null}),
        )
        .await;
    assert_eq!(written["effective"], 21);

    // Refusals: a mistyped value, an unknown key, a sensitive key.
    assert!(
        h.call_err(
            "session.claudeSettings.set",
            json!({"sessionId":session,"key":"cleanupPeriodDays","scope":"local","value":"soon"}),
        )
        .await
        .contains("integer"),
    );
    assert!(
        h.call_err(
            "session.claudeSettings.set",
            json!({"sessionId":session,"key":"noSuchKey","scope":"local","value":1}),
        )
        .await
        .contains("not a Claude Code setting"),
    );
    assert!(
        h.call_err(
            "session.claudeSettings.set",
            json!({"sessionId":session,"key":"env","scope":"user","value":{}}),
        )
        .await
        .contains("not a Claude Code setting"),
    );

    // 2.1.329's: attribution's fields and a skill's listing are written as
    // given, in the file the person chose; a window under 100000 is refused.
    for (key, value) in [
        ("attribution", json!({"commit": "", "sessionUrl": false})),
        ("skillOverrides", json!({"deploy": "off"})),
        ("autoCompactWindow", json!(500_000)),
    ] {
        h.call(
            "session.claudeSettings.set",
            json!({"sessionId":session,"key":key,"scope":"local","value":value}),
        )
        .await;
    }
    let local: Value = serde_json::from_str(
        &std::fs::read_to_string(workspace.join(".claude/settings.local.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        local,
        json!({"attribution": {"commit": "", "sessionUrl": false}, "skillOverrides": {"deploy": "off"}, "autoCompactWindow": 500_000})
    );
    assert!(
        h.call_err(
            "session.claudeSettings.set",
            json!({"sessionId":session,"key":"autoCompactWindow","scope":"local","value":50_000}),
        )
        .await
        .contains("at least 100000"),
    );
    assert!(
        h.call_err(
            "session.claudeSettings.set",
            json!({"sessionId":session,"key":"skillOverrides","scope":"local","value":{"deploy":"hidden"}}),
        )
        .await
        .contains("takes names"),
    );
    h.stop().await;
}
