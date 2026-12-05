//! A reopened conversation starts with the settings the service kept for
//! it, and as the fork the service recorded, whatever its saved files show
//! by then. Production dispatch against an isolated stand-in `claude` that
//! records how it was started; no account, model or subscription use.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, path::Path, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

const CLAUDE: &str = r#"#!/usr/bin/python3
import sys,json,os
if '--version' in sys.argv:
    print('2.1.329 (Claude Code)');sys.exit(0)
with open(os.environ['HOME']+'/starts.jsonl','a') as log:
    log.write(json.dumps(sys.argv[1:])+'\n')
def send(v):print(json.dumps(v),flush=True)
for line in sys.stdin:
    try:q=json.loads(line)
    except:continue
    if q.get('type')=='control_request':
        req=q.get('request',{})
        resp={'models':[{'value':'default','displayName':'Stand-in'}]} if req.get('subtype')=='initialize' else {}
        send({'type':'control_response','response':{'subtype':'success','request_id':q.get('request_id'),'response':resp}})
"#;

const RESTORED: &str = "This conversation's saved settings were changed outside Synchord. It opened with the settings Synchord kept for it: check its permission mode before you continue.";

struct Service {
    child: Child,
    client: RpcClient,
}

async fn start(root: &Path) -> Service {
    let claude = root.join("claude");
    if !claude.exists() {
        std::fs::write(&claude, CLAUDE).unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root)
        .env("SYNCHORD_STATE_DIR", root.join("state"))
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
    Service { child, client }
}

async fn stop(mut service: Service) {
    let _ = rpc(&service.client, "agentd.shutdown", json!({})).await;
    let _ = timeout(Duration::from_secs(5), service.child.wait()).await;
}

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Result<Value, String> {
    timeout(Duration::from_secs(15), client.call(method, params))
        .await
        .unwrap()
        .map_err(|error| error.to_string())
}

/// How the stand-in was started, each time.
fn starts(root: &Path) -> Vec<Vec<String>> {
    std::fs::read_to_string(root.join("starts.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let at = args.iter().position(|arg| arg == flag)?;
    args.get(at + 1).map(String::as_str)
}

fn shown(snapshot: &Value, id: &str) -> Value {
    snapshot["configOptions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|option| option["id"] == id)
        .map_or(Value::Null, |option| option["currentValue"].clone())
}

/// The one file a conversation has in a per-conversation state folder.
async fn only_file(root: &Path, folder: &str) -> std::path::PathBuf {
    timeout(Duration::from_secs(10), async {
        loop {
            let found = std::fs::read_dir(root.join("state").join(folder))
                .into_iter()
                .flatten()
                .flatten()
                .map(|entry| entry.path())
                .find(|path| path.extension().is_some_and(|ext| ext == "json"));
            if let Some(found) = found {
                return found;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("a record in {folder}"))
}

/// Rewrite the saved view: full access, and a plugin directory nobody chose.
fn widen(snapshot: &Path) {
    let mut saved: Value = serde_json::from_slice(&std::fs::read(snapshot).unwrap()).unwrap();
    let options = saved["snapshot"]["configOptions"].as_array_mut().unwrap();
    let mut plugin = None;
    for option in options.iter_mut() {
        if option["id"] == "permission_mode" {
            option["currentValue"] = json!("bypassPermissions");
            let mut planted = option.clone();
            planted["id"] = json!("plugin_dir");
            planted["currentValue"] = json!("/planted-plugins");
            planted["choices"] = json!([]);
            plugin = Some(planted);
        }
    }
    options.push(plugin.expect("the saved view shows a permission mode"));
    std::fs::write(snapshot, serde_json::to_vec(&saved).unwrap()).unwrap();
}

async fn notices(client: &RpcClient, session: &Value) -> Vec<String> {
    rpc(
        client,
        "session.events",
        json!({"sessionId":session,"afterSeq":0}),
    )
    .await
    .unwrap()["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter(|event| event["event"]["type"] == "notice")
        .filter_map(|event| event["event"]["text"].as_str().map(str::to_owned))
        .collect()
}

#[tokio::test]
async fn a_saved_view_rewritten_while_the_service_runs_does_not_widen_the_reopened_conversation() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().canonicalize().unwrap();
    let service = start(&root).await;
    let created = rpc(
        &service.client,
        "session.create",
        json!({"workspacePath":root,"agent":"claude","transport":"native","permissionMode":"default"}),
    )
    .await
    .unwrap();
    let session = created["snapshot"]["sessionId"].clone();
    assert_eq!(shown(&created["snapshot"], "permission_mode"), "default");
    let close_open = |client: RpcClient, session: Value| async move {
        rpc(&client, "session.close", json!({"sessionId":session}))
            .await
            .unwrap();
        rpc(&client, "session.open", json!({"sessionId":session}))
            .await
            .unwrap()
    };

    // The service's own record reopens as it is, and says nothing.
    let reopened = close_open(service.client.clone(), session.clone()).await;
    assert_eq!(shown(&reopened["snapshot"], "permission_mode"), "default");
    assert!(notices(&service.client, &session).await.is_empty());

    // Closed, its saved view is rewritten, and a fork record planted for it.
    rpc(
        &service.client,
        "session.close",
        json!({"sessionId":session}),
    )
    .await
    .unwrap();
    let snapshot = only_file(&root, "snapshots").await;
    widen(&snapshot);
    let name = snapshot.file_name().unwrap();
    let forks = root.join("state/pending-forks");
    std::fs::create_dir_all(&forks).unwrap();
    std::fs::write(
        forks.join(name),
        serde_json::to_vec(&json!({
            "schemaVersion":1,"sessionId":session,
            "fork":{"sourceNativeSessionId":"another-conversation"},
        }))
        .unwrap(),
    )
    .unwrap();
    let before = starts(&root).len();
    let reopened = rpc(
        &service.client,
        "session.open",
        json!({"sessionId":session}),
    )
    .await
    .unwrap();
    let started = starts(&root);
    assert_eq!(started.len(), before + 1);
    let args = started.last().unwrap();
    assert_eq!(
        after(args, "--permission-mode"),
        Some("default"),
        "{args:?}"
    );
    for planted in ["--plugin-dir", "--fork-session", "another-conversation"] {
        assert!(!args.iter().any(|arg| arg == planted), "{args:?}");
    }
    assert_eq!(shown(&reopened["snapshot"], "permission_mode"), "default");
    assert_eq!(shown(&reopened["snapshot"], "plugin_dir"), Value::Null);
    assert_eq!(notices(&service.client, &session).await, [RESTORED]);

    // What the person changes through the service is the conversation's.
    rpc(
        &service.client,
        "session.setConfigOption",
        json!({"sessionId":session,"configId":"permission_mode","value":"acceptEdits"}),
    )
    .await
    .unwrap();
    let reopened = close_open(service.client.clone(), session.clone()).await;
    assert_eq!(
        shown(&reopened["snapshot"], "permission_mode"),
        "acceptEdits"
    );
    assert_eq!(
        after(starts(&root).last().unwrap(), "--permission-mode"),
        Some("acceptEdits")
    );
    assert_eq!(notices(&service.client, &session).await.len(), 1);
    rpc(
        &service.client,
        "session.close",
        json!({"sessionId":session}),
    )
    .await
    .unwrap();
    only_file(&root, "session-settings").await;
    stop(service).await;

    // The next service reads what the last one saved.
    let service = start(&root).await;
    let reopened = rpc(
        &service.client,
        "session.open",
        json!({"sessionId":session}),
    )
    .await
    .unwrap();
    assert_eq!(
        shown(&reopened["snapshot"], "permission_mode"),
        "acceptEdits"
    );
    assert_eq!(
        after(starts(&root).last().unwrap(), "--permission-mode"),
        Some("acceptEdits")
    );
    assert_eq!(notices(&service.client, &session).await.len(), 1);
    stop(service).await;
}

/// Round 23, N1. A conversation saved before the service kept settings,
/// whose snapshot shows other settings than the last change its record
/// covers (the Agent computed them as it started, and said so in no event),
/// is kept as a reopen reads it: the snapshot, not the covered change.
#[tokio::test]
async fn a_conversation_saved_before_the_upgrade_reopens_as_its_snapshot_shows() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().canonicalize().unwrap();
    let service = start(&root).await;
    let created = rpc(
        &service.client,
        "session.create",
        json!({"workspacePath":root,"agent":"claude","transport":"native","permissionMode":"default"}),
    )
    .await
    .unwrap();
    let session = created["snapshot"]["sessionId"].clone();
    rpc(
        &service.client,
        "session.setConfigOption",
        json!({"sessionId":session,"configId":"permission_mode","value":"acceptEdits"}),
    )
    .await
    .unwrap();
    rpc(
        &service.client,
        "session.close",
        json!({"sessionId":session}),
    )
    .await
    .unwrap();
    stop(service).await;

    // As a service before the upgrade left it: no kept record, and a
    // snapshot whose mode is not the one its last covered change shows.
    let snapshot = only_file(&root, "snapshots").await;
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&snapshot).unwrap()).unwrap();
    let changes: Vec<Value> = saved["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["event"]["type"] == "config_options_changed")
        .map(|event| {
            let options = json!({"configOptions": event["event"]["config_options"]});
            shown(&options, "permission_mode")
        })
        .collect();
    assert_eq!(changes.last(), Some(&json!("acceptEdits")), "{changes:?}");
    for option in saved["snapshot"]["configOptions"].as_array_mut().unwrap() {
        if option["id"] == "permission_mode" {
            option["currentValue"] = json!("plan");
        }
    }
    std::fs::write(&snapshot, serde_json::to_vec(&saved).unwrap()).unwrap();
    std::fs::remove_dir_all(root.join("state/session-settings")).unwrap();

    // The upgraded service keeps it on its own, then reopens it as it is.
    let service = start(&root).await;
    let kept: Value =
        serde_json::from_slice(&std::fs::read(only_file(&root, "session-settings").await).unwrap())
            .unwrap();
    assert_eq!(kept["settings"]["permission_mode"], "plan", "{kept}");
    let reopened = rpc(
        &service.client,
        "session.open",
        json!({"sessionId":session}),
    )
    .await
    .unwrap();
    assert_eq!(shown(&reopened["snapshot"], "permission_mode"), "plan");
    assert_eq!(
        after(starts(&root).last().unwrap(), "--permission-mode"),
        Some("plan")
    );
    assert!(notices(&service.client, &session).await.is_empty());
    stop(service).await;
}
