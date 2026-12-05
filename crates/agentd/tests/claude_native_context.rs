//! Native Claude context readings without being asked.
//!
//! The production native adapter over stdio, against an isolated stand-in
//! `claude` executable. No vendor login, model invocation or subscription
//! usage is involved: the stand-in answers `initialize`, one turn result
//! without usage numbers, and `get_context_usage` with a fixed reading.
//!
//! A completed turn reports exactly one `context_usage` event; a cancelled
//! turn reports none and is never left waiting on the query.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

const CLAUDE: &str = r#"#!/usr/bin/python3
import sys,json,threading,time
if '--version' in sys.argv:
    print('2.1.278 (Claude Code)');sys.exit(0)
def send(v):print(json.dumps(v),flush=True)
def control(rid,resp):
    send({'type':'control_response','response':{'subtype':'success','request_id':rid,'response':resp}})
def finish(slow):
    if slow:time.sleep(3)
    send({'type':'result','subtype':'success','result':'done','is_error':False,'stop_reason':'completed'})
for line in sys.stdin:
    try:q=json.loads(line)
    except:continue
    if q.get('type')=='control_request':
        rid=q.get('request_id');sub=q.get('request',{}).get('subtype')
        if sub=='initialize':
            control(rid,{'models':[{'value':'default','displayName':'Stand-in'}]})
        elif sub=='get_context_usage':
            control(rid,{'total_tokens':1234,'context_window':200000})
        else:control(rid,{})
        continue
    if q.get('type')=='user':
        content=q.get('message',{}).get('content','')
        if not isinstance(content,str):content=''
        if content.strip()=='/compact':
            send({'type':'system','subtype':'compact_boundary','compact_metadata':{'trigger':'manual','pre_tokens':22427,'postTokens':6274}})
            finish(False)
            continue
        threading.Thread(target=finish,args=('slow' in content,),daemon=True).start()
        continue
"#;

struct Harness {
    // Held only to keep the fixture directory alive for the session.
    #[allow(dead_code)]
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
    session_id: Value,
}

impl Harness {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let claude = root.path().join("claude");
        std::fs::write(&claude, CLAUDE).unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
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
        // The test polls `session.events`; live notifications are drained so
        // the daemon's pipe never blocks. This turn flow asks for no
        // approvals, so nothing drained here needs an answer.
        tokio::spawn(async move { while inbox.recv().await.is_some() {} });
        let created = rpc(
            &client,
            "session.create",
            json!({"workspacePath":root.path(),"agent":"claude","transport":"native"}),
        )
        .await;
        let session_id = created["snapshot"]["sessionId"].clone();
        assert!(session_id.is_string(), "{created}");
        Self {
            root,
            child,
            client,
            session_id,
        }
    }

    async fn events(&self) -> Vec<Value> {
        rpc(
            &self.client,
            "session.events",
            json!({"sessionId":self.session_id,"afterSeq":0}),
        )
        .await["events"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    async fn wait_for_turn_completed(&self, turn_id: &Value) -> Value {
        timeout(Duration::from_secs(10), async {
            loop {
                for event in self.events().await {
                    if event["turnId"] == *turn_id && event["event"]["type"] == "turn_completed" {
                        return event["event"].clone();
                    }
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .expect("turn completion deadline")
    }

    async fn context_usages(&self, turn_id: &Value) -> Vec<Value> {
        self.events()
            .await
            .into_iter()
            .filter(|event| {
                event["turnId"] == *turn_id && event["event"]["type"] == "context_usage"
            })
            .map(|event| event["event"].clone())
            .collect()
    }

    async fn stop(mut self) {
        rpc(&self.client, "agentd.shutdown", json!({})).await;
        let _ = timeout(Duration::from_secs(5), self.child.wait()).await;
    }
}

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Value {
    timeout(Duration::from_secs(10), client.call(method, params))
        .await
        .unwrap()
        .unwrap_or_else(|error| panic!("{method} failed: {error}"))
}

#[tokio::test]
async fn compaction_reading_carries_the_boundary_after_size() {
    let harness = Harness::new().await;
    let admitted = rpc(
        &harness.client,
        "session.compact",
        json!({"sessionId":harness.session_id}),
    )
    .await;
    assert_eq!(admitted["state"], "accepted", "{admitted}");
    let reading = timeout(Duration::from_secs(10), async {
        loop {
            let reading = rpc(
                &harness.client,
                "session.context",
                json!({"sessionId":harness.session_id}),
            )
            .await;
            if reading["compaction"]["state"] == "completed" {
                return reading;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("compaction reading deadline");
    assert_eq!(reading["compaction"]["beforeTokens"], 22427, "{reading}");
    assert_eq!(reading["compaction"]["afterTokens"], 6274, "{reading}");
    harness.stop().await;
}

#[tokio::test]
async fn completed_turns_report_one_reading_and_a_cancelled_turn_reports_none() {
    let harness = Harness::new().await;
    for prompt in ["first turn", "second turn"] {
        let started = rpc(
            &harness.client,
            "turn.start",
            json!({"sessionId":harness.session_id,"prompt":prompt}),
        )
        .await;
        let turn_id = started["turnId"].clone();
        let completed = harness.wait_for_turn_completed(&turn_id).await;
        assert_eq!(completed["status"], "completed", "{completed}");
        // The reading follows the turn through one control query, so poll
        // for it rather than assuming it precedes completion.
        let usages = timeout(Duration::from_secs(10), async {
            loop {
                let usages = harness.context_usages(&turn_id).await;
                if !usages.is_empty() {
                    return usages;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .expect("context reading deadline");
        assert_eq!(usages.len(), 1, "{usages:?}");
        assert_eq!(usages[0]["used"], 1234);
        assert_eq!(usages[0]["size"], 200000);
        // One per turn at most: no second reading arrives behind the first.
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(harness.context_usages(&turn_id).await.len(), 1);
    }

    let started = rpc(
        &harness.client,
        "turn.start",
        json!({"sessionId":harness.session_id,"prompt":"slow please"}),
    )
    .await;
    let turn_id = started["turnId"].clone();
    let cancelled = rpc(
        &harness.client,
        "turn.cancel",
        json!({"sessionId":harness.session_id,"turnId":turn_id}),
    )
    .await;
    assert_eq!(cancelled["cancelled"], true, "{cancelled}");
    let completed = harness.wait_for_turn_completed(&turn_id).await;
    assert_eq!(completed["status"], "cancelled", "{completed}");
    // A cancelled turn must not be left waiting on the query, and reports
    // nothing: the wait here is the assertion, not a race.
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(harness.context_usages(&turn_id).await.is_empty());
    harness.stop().await;
}
