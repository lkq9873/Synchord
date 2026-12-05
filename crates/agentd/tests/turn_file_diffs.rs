//! Production turn-diff and command metadata events, with durable replay.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};

const CLAUDE: &str = r#"#!/usr/bin/python3
import json,sys
if '--version' in sys.argv:print('2.1.289 (Claude Code)');sys.exit(0)
def send(v):print(json.dumps(v),flush=True)
for line in sys.stdin:
 q=json.loads(line)
 if q.get('type')=='control_request':
  send({'type':'control_response','response':{'subtype':'success','request_id':q['request_id'],'response':{'models':[{'value':'default','displayName':'Fixture'}]}}});continue
 if q.get('type')!='user':continue
 prompt=q['message']['content']
 if 'second' not in str(prompt):
  send({'type':'assistant','message':{'content':[{'type':'tool_use','id':'write','name':'Write','input':{'file_path':'a.txt','content':'one\n'}}]}})
  send({'type':'user','message':{'content':[{'type':'tool_result','tool_use_id':'write','content':'Created'}]},'tool_use_result':{'type':'create','filePath':'a.txt','content':'one\n','structuredPatch':[]}})
  send({'type':'assistant','message':{'content':[{'type':'tool_use','id':'edit','name':'Edit','input':{'file_path':'a.txt','old_string':'one','new_string':'two'}}]}})
  send({'type':'user','message':{'content':[{'type':'tool_result','tool_use_id':'edit','content':'Edited'}]},'tool_use_result':{'filePath':'a.txt','structuredPatch':[{'oldStart':1,'oldLines':1,'newStart':1,'newLines':1,'lines':['-one','+two']}]}})
 else:
  send({'type':'assistant','message':{'content':[{'type':'tool_use','id':'write','name':'Write','input':{'file_path':'b.txt','content':'second\n'}}]}})
  send({'type':'user','message':{'content':[{'type':'tool_result','tool_use_id':'write','content':'Created'}]},'tool_use_result':{'type':'create','filePath':'b.txt','content':'second\n','structuredPatch':[]}})
 send({'type':'result','subtype':'success','result':'Done','is_error':False,'stop_reason':'completed'})
"#;

struct Harness {
    root: tempfile::TempDir,
    process: Child,
    rpc: RpcClient,
    session: Value,
}
async fn call(rpc: &RpcClient, method: &str, params: Value) -> Value {
    timeout(Duration::from_secs(12), rpc.call(method, params))
        .await
        .unwrap()
        .unwrap()
}
impl Harness {
    async fn new(agent: &str, fixture: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(agent);
        std::fs::write(&path, fixture).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut process = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env(
                if agent == "claude" {
                    "SYNCHORD_CLAUDE_PATH"
                } else {
                    "SYNCHORD_MUSE_PATH"
                },
                path,
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (rpc, mut inbox) = connect_rpc(
            process.stdout.take().unwrap(),
            process.stdin.take().unwrap(),
        );
        tokio::spawn(async move { while inbox.recv().await.is_some() {} });
        let created=call(&rpc,"session.create",json!({"agent":agent,"transport":if agent=="claude" {"native"} else {"msp"},"workspacePath":root.path()})).await;
        Self {
            root,
            process,
            rpc,
            session: created["snapshot"]["sessionId"].clone(),
        }
    }
    async fn turn(&self, prompt: &str) -> (Value, Vec<Value>) {
        let turn = call(
            &self.rpc,
            "turn.start",
            json!({"sessionId":self.session,"prompt":prompt}),
        )
        .await["turnId"]
            .clone();
        let events = timeout(Duration::from_secs(10), async {
            loop {
                let page = call(
                    &self.rpc,
                    "session.events",
                    json!({"sessionId":self.session,"afterSeq":0}),
                )
                .await;
                let events = page["events"].as_array().unwrap();
                if events
                    .iter()
                    .any(|e| e["turnId"] == turn && e["event"]["type"] == "turn_completed")
                {
                    break events.clone();
                }
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        (turn, events)
    }
    async fn stop(&mut self) {
        let _ = call(&self.rpc, "agentd.shutdown", json!({})).await;
        timeout(Duration::from_secs(8), self.process.wait())
            .await
            .unwrap()
            .unwrap();
    }
}
fn latest(events: &[Value], turn: &Value) -> String {
    events
        .iter()
        .rev()
        .find(|e| e["turnId"] == *turn && e["event"]["type"] == "turn_diff_updated")
        .unwrap()["event"]["diff"]["text"]
        .as_str()
        .unwrap()
        .into()
}

#[tokio::test]
async fn claude_changes_reach_turn_diff_and_survive_passive_replay() {
    let mut h = Harness::new("claude", CLAUDE).await;
    let (first, events) = h.turn("first").await;
    let diff = latest(&events, &first);
    assert!(diff.contains("--- /dev/null\n+++ b/a.txt\n@@ -0,0 +1,1 @@\n+one"));
    assert!(diff.contains("--- a/a.txt\n+++ b/a.txt\n@@ -1,1 +1,1 @@\n-one\n+two"));
    let (second, events) = h.turn("second").await;
    assert!(latest(&events, &second).contains("b.txt"));
    assert!(!latest(&events, &second).contains("a.txt"));
    call(&h.rpc, "session.close", json!({"sessionId":h.session})).await;
    let replay = call(
        &h.rpc,
        "session.events",
        json!({"sessionId":h.session,"afterSeq":0}),
    )
    .await;
    assert_eq!(latest(replay["events"].as_array().unwrap(), &first), diff);
    h.stop().await;
}

#[tokio::test]
async fn muse_reads_native_patches_once_and_keeps_unavailable_and_invalid_evidence_explicit() {
    let mut h = Harness::new("muse", include_str!("fixtures/muse-patches.py")).await;
    let (first, events) = h.turn("patches").await;
    let diff = latest(&events, &first);
    assert!(diff.contains("+漢字") && diff.contains("+new file"));
    assert!(diff.contains("Diff unavailable for unavailable.txt"));
    let reads = std::fs::read_to_string(h.root.path().join("patch-reads")).unwrap();
    let pages: Vec<Value> = reads
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert!(pages.len() > 1);
    assert_eq!(
        pages.iter().filter(|p| p["offsetBytes"] == 0).count(),
        1,
        "the completed/duplicate revisions retain the fetched patch"
    );
    let (second, events) = h.turn("bad-page").await;
    assert!(
        !latest(&events, &second).contains("漢字"),
        "invalid pages cannot publish the earlier turn's patch"
    );
    assert!(events.iter().any(|e| {
        e["turnId"] == second
            && e["event"]["type"] == "notice"
            && e["event"]["text"]
                .as_str()
                .is_some_and(|s| s.contains("invalid identity"))
    }));
    call(&h.rpc, "session.close", json!({"sessionId":h.session})).await;
    let replay = call(
        &h.rpc,
        "session.events",
        json!({"sessionId":h.session,"afterSeq":0}),
    )
    .await;
    assert_eq!(
        latest(replay["events"].as_array().unwrap(), &first),
        diff,
        "patch survived journal compaction and passive replay"
    );
    h.stop().await;
}

#[tokio::test]
async fn claude_git_operations_survive_failure_and_replay_without_stdout_inference() {
    const CLI: &str = r#"#!/usr/bin/python3
import json,sys
if '--version' in sys.argv:print('2.1.289 (Claude Code)');sys.exit(0)
def send(v):print(json.dumps(v),flush=True)
for line in sys.stdin:
 q=json.loads(line)
 if q.get('type')=='control_request':
  send({'type':'control_response','response':{'subtype':'success','request_id':q['request_id'],'response':{'models':[{'value':'default','displayName':'Fixture'}]}}});continue
 if q.get('type')!='user':continue
 unreported='unreported' in str(q['message']['content'])
 send({'type':'assistant','message':{'content':[{'type':'tool_use','id':'git-tool','name':'Bash','input':{'command':'git commit && git push && git rebase main && gh pr merge 7'}}]}})
 reported={'stdout':'[probe 50b401c] committed','stderr':''}
 if not unreported:reported['gitOperation']={'commit':{'sha':'50b401c','kind':'amended','branch':'probe'},'push':{'branch':'probe'},'branch':{'ref':'main','action':'rebased'},'pr':{'number':7,'url':'https://github.com/example/repo/pull/7','action':'merged'}}
 send({'type':'user','message':{'content':[{'type':'tool_result','tool_use_id':'git-tool','content':'Exit code 1\nA later command failed','is_error':True}]},'tool_use_result':reported})
 send({'type':'result','subtype':'success','result':'Done','is_error':False,'stop_reason':'completed'})
"#;
    let mut h = Harness::new("claude", CLI).await;
    let (first, events) = h.turn("reported").await;
    let command = events
        .iter()
        .find(|e| {
            e["turnId"] == first
                && e["event"]["type"] == "tool_call"
                && e["event"]["status"] == "failed"
        })
        .unwrap();
    let detail = &command["event"]["detail"];
    assert_eq!(detail["exit_code"], 1);
    let operation = detail["gitOperation"].clone();
    assert_eq!(operation["commit"]["sha"], "50b401c");
    assert_eq!(operation["commit"]["kind"], "amended");
    assert_eq!(operation["push"]["branch"], "probe");
    assert_eq!(operation["branch"]["ref"], "main");
    assert_eq!(operation["pullRequest"]["number"], 7);
    let (second, events) = h.turn("unreported").await;
    assert!(
        events
            .iter()
            .filter(|e| e["turnId"] == second && e["event"]["type"] == "tool_call")
            .all(|e| e["event"]["detail"].get("gitOperation").is_none())
    );
    call(&h.rpc, "session.close", json!({"sessionId":h.session})).await;
    let replay = call(
        &h.rpc,
        "session.events",
        json!({"sessionId":h.session,"afterSeq":0}),
    )
    .await;
    assert!(
        replay["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["turnId"] == first && e["event"]["detail"]["gitOperation"] == operation)
    );
    h.stop().await;
}
