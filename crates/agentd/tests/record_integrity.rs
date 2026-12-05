//! Each test
//! states what should hold and fails on `origin/main` 51d7c74b; they go with
//! the fixes.
//!
//! The production service over stdio against a stand-in `claude` that records
//! the arguments each of its processes was started with. No vendor login, no
//! model, no account.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, path::PathBuf, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};

/// Answers a prompt at once. With a file `refuse-resume` in its home it
/// refuses `--resume`, as Claude Code does for a conversation it cannot find.
const CLAUDE: &str = r#"#!/usr/bin/python3
import sys,json,os
if '--version' in sys.argv:
    print('2.1.280 (Claude Code)');sys.exit(0)
home=os.environ['HOME']
if len(sys.argv)>1 and sys.argv[1]=='agents':
    import time
    open(home+'/agents-waiting','w').close()
    while not os.path.exists(home+'/agents-release'):time.sleep(.01)
    print('[{"name":"late-old-process","status":"done"}]',flush=True)
    sys.exit(0)
open(home+'/launches.jsonl','a').write(json.dumps(sys.argv[1:])+'\n')
if '--resume' in sys.argv and os.path.exists(home+'/refuse-resume'):
    sys.stderr.write('No conversation found with session ID\n');sys.exit(1)
launched=sys.argv[sys.argv.index('--permission-mode')+1]
def send(v):print(json.dumps(v),flush=True)
for line in sys.stdin:
    try:q=json.loads(line)
    except:continue
    if q.get('type')=='control_request':
        rid=q.get('request_id');sub=q.get('request',{}).get('subtype')
        resp={'models':[{'value':'default','displayName':'Stand-in'}]} if sub=='initialize' else {}
        send({'type':'control_response','response':{'subtype':'success','request_id':rid,'response':resp}})
    elif q.get('type')=='user':
        send({'type':'system','subtype':'init','permissionMode':launched,'model':'default'})
        send({'type':'result','subtype':'success','result':'done','is_error':False,'stop_reason':'completed'})
"#;

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
    events: std::sync::Arc<tokio::sync::Mutex<Vec<Value>>>,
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
        let events = std::sync::Arc::new(tokio::sync::Mutex::new(Vec::new()));
        let received = events.clone();
        tokio::spawn(async move {
            while let Some(message) = inbox.recv().await {
                if let synchord_protocol::RpcInbound::Notification(notification) = message {
                    received.lock().await.push(notification.params);
                }
            }
        });
        Self {
            root,
            child,
            client,
            events,
        }
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        timeout(Duration::from_secs(60), self.client.call(method, params))
            .await
            .expect("the service answers in time")
            .map_err(|error| error.to_string())
    }

    /// A conversation the person set to ask before it acts.
    async fn create_asking(&self) -> Value {
        let created = self
            .call(
                "session.create",
                json!({"workspacePath":self.root.path(),"agent":"claude","transport":"native",
                    "permissionMode":"default"}),
            )
            .await
            .unwrap();
        created["snapshot"]["sessionId"].clone()
    }

    /// Send a prompt and wait for its turn to end, as the live conversation
    /// shows it. The turn's id, or the refusal.
    async fn turn(&self, session: &Value, prompt: &str) -> Result<Value, String> {
        let started = self
            .call("turn.start", json!({"sessionId":session,"prompt":prompt}))
            .await?;
        let turn = started["turnId"].clone();
        timeout(Duration::from_secs(20), async {
            loop {
                let snapshot = self
                    .call("session.snapshot", json!({"sessionId":session}))
                    .await
                    .unwrap();
                let ended = snapshot["turns"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|entry| entry["turnId"] == turn && entry["status"] != "running");
                if ended {
                    return;
                }
                sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the turn ends");
        Ok(turn)
    }

    async fn close(&self, session: &Value) {
        self.call("session.close", json!({"sessionId":session}))
            .await
            .unwrap();
    }

    /// The `--permission-mode` of every Claude process started so far.
    fn launched_modes(&self) -> Vec<String> {
        std::fs::read_to_string(self.root.path().join("launches.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| {
                let argv: Vec<String> = serde_json::from_str(line).unwrap();
                let flag = argv
                    .iter()
                    .position(|arg| arg == "--permission-mode")
                    .unwrap();
                argv[flag + 1].clone()
            })
            .collect()
    }

    /// The one conversation's snapshot file.
    fn snapshot_file(&self) -> PathBuf {
        let mut files: Vec<PathBuf> =
            std::fs::read_dir(self.root.path().join("state").join("snapshots"))
                .unwrap()
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
                .collect();
        assert_eq!(files.len(), 1, "one conversation, one snapshot: {files:?}");
        files.remove(0)
    }

    /// Cut the snapshot in half, as a damaged file is found.
    fn damage_snapshot(&self) {
        let file = self.snapshot_file();
        let bytes = std::fs::read(&file).unwrap();
        std::fs::write(&file, &bytes[..bytes.len() / 2]).unwrap();
    }

    async fn stop(mut self) {
        let _ = self.client.call("agentd.shutdown", json!({})).await;
        let _ = timeout(Duration::from_secs(5), self.child.wait()).await;
    }
}

/// F2. A conversation kept on "ask", with a finished turn, whose snapshot is
/// damaged while it is closed. Opening it may refuse, or open with what is
/// left and say so; it must not come back as a conversation that was never
/// used, and its Agent must not be started with more access than it had.
#[tokio::test]
async fn a_damaged_snapshot_does_not_reopen_the_conversation_as_new_and_in_full_access() {
    let h = Harness::new().await;
    let session = h.create_asking().await;
    h.turn(&session, "hello").await.unwrap();
    h.close(&session).await;
    assert_eq!(h.launched_modes(), ["default"]);

    h.damage_snapshot();
    let reopened = h.call("session.open", json!({"sessionId":session})).await;

    let mut wrong = Vec::new();
    let modes = h.launched_modes();
    if modes.iter().any(|mode| mode != "default") {
        wrong.push(format!(
            "the conversation was on `default` (ask) and its Agent was started again with --permission-mode {:?}",
            modes.last().unwrap()
        ));
    }
    if let Ok(reopened) = &reopened
        && reopened["snapshot"]["turns"]
            .as_array()
            .is_some_and(|turns| turns.is_empty())
        && reopened["unavailableReason"].is_null()
    {
        wrong.push(
            "it opened live with no turns and no word that its record could not be read".to_owned(),
        );
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    h.stop().await;
}

/// F2, its identity. The Agent cannot resume the native conversation. With
/// the record whole the person is asked first (-32005); with the snapshot
/// damaged the conversation counts as never used and gets a new Agent
/// conversation unasked.
#[tokio::test]
async fn a_damaged_snapshot_does_not_let_the_agent_conversation_be_replaced_unasked() {
    let h = Harness::new().await;
    let session = h.create_asking().await;
    h.turn(&session, "hello").await.unwrap();
    h.close(&session).await;
    std::fs::write(h.root.path().join("refuse-resume"), "").unwrap();

    // The control: this is what a failed resume of a used conversation does.
    let asked = h
        .call("session.open", json!({"sessionId":session}))
        .await
        .expect_err("a used conversation that cannot be resumed is not replaced unasked");
    assert!(asked.contains("could not recover"), "{asked}");

    h.damage_snapshot();
    let reopened = h.call("session.open", json!({"sessionId":session})).await;
    assert!(
        reopened.is_err(),
        "with its snapshot damaged the same conversation was given a new Agent conversation without the question: nativeResumed = {}",
        reopened.as_ref().unwrap()["nativeResumed"]
    );
    h.stop().await;
}

/// F1, end to end. A message over the 1 MiB one recorded event may be. It may
/// be refused, cut or left out of the record; the turns after it are still the
/// conversation's when it is next opened from disk.
#[tokio::test]
async fn a_message_too_large_to_save_does_not_cost_the_turns_after_it() {
    let h = Harness::new().await;
    let session = h.create_asking().await;
    let _ = h.turn(&session, &"x".repeat(1_100_000)).await;
    let small = h.turn(&session, "a small question").await.unwrap();
    h.close(&session).await;

    let reopened = h
        .call("session.open", json!({"sessionId":session}))
        .await
        .unwrap();
    let turns = reopened["snapshot"]["turns"].as_array().unwrap();
    assert!(
        turns.iter().any(|turn| turn["turnId"] == small),
        "the turn after the large message is gone from the reopened conversation; it holds {} turn(s)",
        turns.len()
    );
    h.stop().await;
}

/// The detached /agents command survives close_and_wait. Release it only
/// after the successor owns the conversation; its old sequence must never
/// enter that conversation's journal or desktop stream.
#[tokio::test]
async fn a_closed_sessions_delayed_command_cannot_write_into_its_successor() {
    let h = Harness::new().await;
    let session = h.create_asking().await;
    h.turn(&session, "hello").await.unwrap();
    let old = h
        .call(
            "turn.start",
            json!({"sessionId":session,"prompt":"/agents"}),
        )
        .await
        .unwrap()["turnId"]
        .clone();
    timeout(Duration::from_secs(5), async {
        while !h.root.path().join("agents-waiting").exists() {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    h.close(&session).await;
    h.call("session.open", json!({"sessionId":session}))
        .await
        .unwrap();
    std::fs::write(h.root.path().join("agents-release"), "").unwrap();
    let late = timeout(Duration::from_millis(700), async {
        loop {
            if h.events.lock().await.iter().any(|n| {
                n["event"]["turnId"] == old && n["event"]["event"]["type"] == "command_output"
            }) {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    let integrity = h
        .call("session.events", json!({"sessionId":session,"afterSeq":0}))
        .await;
    assert!(
        late.is_err() && integrity.is_ok(),
        "closed /agents delivered late = {}; successor journal = {integrity:?}",
        late.is_ok()
    );
    h.turn(&session, "the successor's turn").await.unwrap();
    h.call("session.events", json!({"sessionId":session,"afterSeq":0}))
        .await
        .unwrap();
    h.close(&session).await;
    h.call("session.open", json!({"sessionId":session}))
        .await
        .unwrap();
    h.stop().await;
}

#[tokio::test]
async fn missing_snapshot_refuses_even_explicit_replacement_and_deferred_open_without_changing_identity()
 {
    let h = Harness::new().await;
    let session = h.create_asking().await;
    h.turn(&session, "keep my identity").await.unwrap();
    h.close(&session).await;
    let index = h.root.path().join("state/state.json");
    // All authoritative identity bytes must survive both refusal paths.
    let before = std::fs::read(&index).unwrap();
    std::fs::remove_file(h.snapshot_file()).unwrap();
    for extra in [json!({"allowReplacement":true}), json!({"deferStart":true})] {
        let mut params = extra;
        params["sessionId"] = session.clone();
        let error = h.call("session.open", params).await.unwrap_err();
        assert!(error.contains("Recorded history is unavailable"), "{error}");
    }
    assert_eq!(h.launched_modes(), ["default"]);
    assert_eq!(std::fs::read(index).unwrap(), before);
    h.stop().await;
}

#[tokio::test]
async fn prompt_and_steer_limits_count_json_escaping_and_leave_following_turns_recorded() {
    let h = Harness::new().await;
    let session = h.create_asking().await;
    let turn = h.turn(&session, "before").await.unwrap();
    for prompt in ["x".repeat(1_100_000), "\u{0001}".repeat(180_000)] {
        for method in ["turn.start", "turn.steer"] {
            let error = h
                .call(
                    method,
                    json!({"sessionId":session,"turnId":turn,"prompt":prompt}),
                )
                .await
                .unwrap_err();
            assert!(error.contains("too large to save"), "{method}: {error}");
        }
    }
    let after = h.turn(&session, "after").await.unwrap();
    h.close(&session).await;
    let reopened = h
        .call("session.open", json!({"sessionId":session}))
        .await
        .unwrap();
    assert_eq!(reopened["snapshot"]["turns"].as_array().unwrap().len(), 2);
    assert!(
        reopened["snapshot"]["turns"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["turnId"] == after)
    );
    h.stop().await;
}

#[tokio::test]
async fn an_absent_snapshot_and_journal_do_not_create_a_new_record_or_allow_replacement() {
    let h = Harness::new().await;
    let session = h.create_asking().await;
    h.turn(&session, "keep this used conversation")
        .await
        .unwrap();
    h.close(&session).await;
    let index = h.root.path().join("state/state.json");
    let identity = std::fs::read(&index).unwrap();
    std::fs::remove_file(h.snapshot_file()).unwrap();
    let journal = std::fs::read_dir(h.root.path().join("state/events"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "jsonl"))
        .unwrap();
    std::fs::remove_file(&journal).unwrap();
    std::fs::write(h.root.path().join("refuse-resume"), "").unwrap();
    for defer in [false, true] {
        let error = h.call("session.open", json!({"sessionId":session,"allowReplacement":true,"deferStart":defer}))
            .await.expect_err("absence of both records is not evidence that this native conversation was never used");
        assert!(error.contains("Recorded history is unavailable"), "{error}");
        assert!(
            !journal.exists(),
            "opening must not initialize an empty replacement record"
        );
    }
    assert_eq!(std::fs::read(index).unwrap(), identity);
    assert_eq!(h.launched_modes(), ["default"]);
    h.stop().await;
}

#[tokio::test]
async fn an_invalid_existing_journal_is_not_reset_to_an_empty_record() {
    for keep_snapshot in [false, true] {
        let h = Harness::new().await;
        let session = h.create_asking().await;
        h.turn(&session, "retain the saved identity").await.unwrap();
        h.close(&session).await;
        let index = h.root.path().join("state/state.json");
        let identity = std::fs::read(&index).unwrap();
        if !keep_snapshot {
            std::fs::remove_file(h.snapshot_file()).unwrap();
        }
        let journal = std::fs::read_dir(h.root.path().join("state/events"))
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|e| e == "jsonl"))
            .unwrap();
        let invalid = b"not a journal\n";
        std::fs::write(&journal, invalid).unwrap();
        std::fs::write(h.root.path().join("refuse-resume"), "").unwrap();
        let error = h
            .call(
                "session.open",
                json!({"sessionId":session,"allowReplacement":true}),
            )
            .await
            .expect_err("unreadable saved history must not be reset on an existing open");
        assert!(error.contains("Recorded history is unavailable"), "{error}");
        assert_eq!(std::fs::read(journal).unwrap(), invalid);
        assert_eq!(std::fs::read(index).unwrap(), identity);
        assert_eq!(h.launched_modes(), ["default"]);
        h.stop().await;
    }
}
