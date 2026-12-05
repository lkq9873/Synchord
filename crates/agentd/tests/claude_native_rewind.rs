//! Restoring files from Claude Code's checkpoints through production
//! dispatch: what a restore would change, the restore itself recorded as a
//! turn of its own, and the refusals. An isolated stand-in `claude` that
//! answers `rewind_files` the way Claude Code 2.1.280 did on 2026-09-26 and
//! records its environment; no account, model or subscription use.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

const CLAUDE: &str = r#"#!/usr/bin/python3
import sys,json,os,threading,time
from pathlib import Path
if '--version' in sys.argv:
    print('2.1.280 (Claude Code)');sys.exit(0)
home=os.environ['HOME']
open(home+'/checkpointing','w').write(os.environ.get('CLAUDE_CODE_ENABLE_SDK_FILE_CHECKPOINTING',''))
log=open(home+'/frames.jsonl','a')
def send(v):print(json.dumps(v),flush=True)
def control(rid,resp):
    send({'type':'control_response','response':{'subtype':'success','request_id':rid,'response':resp}})
def refuse(rid,error):
    send({'type':'control_response','response':{'subtype':'error','request_id':rid,'error':error}})
session=next(sys.argv[sys.argv.index(flag)+1] for flag in ('--session-id','--resume') if flag in sys.argv)
transcript=Path(home)/'.claude/projects/checkpoint-fixture'/f'{session}.jsonl'
transcript.parent.mkdir(parents=True,exist_ok=True)
turns=[json.loads(row)['uuid'] for row in transcript.read_text().splitlines()] if transcript.exists() else []
def finish(slow):
    if slow:time.sleep(2)
    send({'type':'result','subtype':'success','result':'done','is_error':False,'stop_reason':'completed'})
for line in sys.stdin:
    try:q=json.loads(line)
    except:continue
    log.write(json.dumps(q)+'\n');log.flush()
    if q.get('type')=='control_request':
        rid=q.get('request_id');req=q.get('request',{});sub=req.get('subtype')
        if sub=='initialize':
            control(rid,{'models':[{'value':'default','displayName':'Stand-in'}]})
        elif sub=='rewind_files':
            known=req.get('user_message_id') in turns[:1]
            files=['notes.txt']
            if os.path.exists(os.getcwd()+'/extra.txt'):
                files.append('extra.txt')
            if req.get('dry_run'):
                control(rid,{'canRewind':True,'filesChanged':[os.getcwd()+'/'+p for p in files],'insertions':1,'deletions':1} if known
                        else {'canRewind':False,'error':'No file checkpoint found for this message.'})
            elif known:
                skipped=int(open(home+'/skipped-links').read()) if os.path.exists(home+'/skipped-links') else 0
                for path in files[skipped:]:
                    open(os.getcwd()+'/'+path,'w').write('original\n')
                control(rid,{'canRewind':True,'skippedLinks':skipped})
            else:
                refuse(rid,'No file checkpoint found for this message.')
        else:control(rid,{})
        continue
    if q.get('type')=='user':
        turns.append(q.get('uuid'))
        with transcript.open('a') as f:
            f.write(json.dumps({'type':'user','uuid':q['uuid'],'cwd':os.getcwd()})+'\n')
        content=q.get('message',{}).get('content','')
        threading.Thread(target=finish,args=(isinstance(content,str) and 'slow' in content,),daemon=True).start()
"#;

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
    session_id: Value,
}

impl Harness {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let workspace = root.path().canonicalize().unwrap();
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
        tokio::spawn(async move { while inbox.recv().await.is_some() {} });
        let created = rpc(
            &client,
            "session.create",
            json!({"workspacePath":workspace,"agent":"claude","transport":"native"}),
        )
        .await
        .unwrap();
        let rewind = created["snapshot"]["commands"]
            .as_array()
            .unwrap()
            .iter()
            .find(|command| command["name"] == "rewind")
            .cloned()
            .expect("/rewind is offered");
        assert_eq!(rewind["action"]["type"], "rewind_files");
        let session_id = created["snapshot"]["sessionId"].clone();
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
        .await
        .unwrap()["events"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    /// What Synchord wrote to the stand-in's input.
    fn frames(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("frames.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }
}

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Result<Value, String> {
    timeout(Duration::from_secs(10), client.call(method, params))
        .await
        .unwrap()
        .map_err(|error| error.to_string())
}

async fn turn_done(h: &Harness, turn: &Value) -> Vec<Value> {
    timeout(Duration::from_secs(10), async {
        loop {
            let events = h.events().await;
            if events
                .iter()
                .any(|event| event["turnId"] == *turn && event["event"]["type"] == "turn_completed")
            {
                return events;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the turn ends")
}

#[tokio::test]
async fn a_restore_says_what_changes_then_puts_the_files_back_as_a_turn_of_its_own() {
    let mut h = Harness::new().await;
    std::fs::write(h.root.path().join("notes.txt"), "changed\n").unwrap();
    assert_eq!(
        std::fs::read_to_string(h.root.path().join("checkpointing")).unwrap(),
        "true",
        "Claude Code keeps checkpoints only when asked"
    );
    let first = rpc(
        &h.client,
        "turn.start",
        json!({"sessionId":h.session_id,"prompt":"Write the notes"}),
    )
    .await
    .unwrap()["turnId"]
        .clone();
    turn_done(&h, &first).await;

    let preview = rpc(
        &h.client,
        "session.rewindFiles",
        json!({"sessionId":h.session_id,"turnId":first,"dryRun":true}),
    )
    .await
    .unwrap();
    assert_eq!(preview["canRewind"], true);
    assert_eq!(preview["filesChanged"], json!(["notes.txt"]));
    assert_eq!(
        (preview["insertions"].clone(), preview["deletions"].clone()),
        (json!(1), json!(1))
    );
    assert_eq!(
        std::fs::read_to_string(h.root.path().join("notes.txt")).unwrap(),
        "changed\n",
        "a dry run changes nothing"
    );

    let done = rpc(
        &h.client,
        "session.rewindFiles",
        json!({"sessionId":h.session_id,"turnId":first}),
    )
    .await
    .unwrap();
    assert_eq!(done["filesChanged"], json!(["notes.txt"]));
    assert_eq!(
        std::fs::read_to_string(h.root.path().join("notes.txt")).unwrap(),
        "original\n"
    );
    let events = h.events().await;
    let restore = events
        .iter()
        .rev()
        .find(|event| event["event"]["type"] == "turn_started")
        .unwrap();
    assert_eq!(restore["event"]["prompt"], "/rewind");
    let turn = restore["turnId"].clone();
    let events = turn_done(&h, &turn).await;
    let output = events
        .iter()
        .find(|event| event["turnId"] == turn && event["event"]["type"] == "command_output")
        .unwrap()["event"]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        output,
        "Restored 1 file to how it was before the message of turn 1:\n- `notes.txt`\n\n+1 −1 lines."
    );
    // Asked of the CLI by the message's own id; no prompt reached the model.
    let asked: Vec<Value> = h
        .frames()
        .into_iter()
        .filter(|frame| frame["request"]["subtype"] == "rewind_files")
        .collect();
    assert!(
        asked
            .iter()
            .all(|frame| frame["request"]["user_message_id"] == first)
    );
    assert!(
        !h.frames()
            .iter()
            .any(|frame| frame["type"] == "user" && frame["message"]["content"] == "/rewind")
    );
    let _ = rpc(&h.client, "agentd.shutdown", json!({})).await;
    let _ = timeout(Duration::from_secs(5), h.child.wait()).await;
}

#[tokio::test]
async fn a_restore_distinguishes_skipping_every_file_from_skipping_some() {
    let mut h = Harness::new().await;
    std::fs::write(h.root.path().join("notes.txt"), "changed\n").unwrap();
    std::fs::write(h.root.path().join("skipped-links"), "1").unwrap();
    let first = rpc(
        &h.client,
        "turn.start",
        json!({"sessionId":h.session_id,"prompt":"Write the notes"}),
    )
    .await
    .unwrap()["turnId"]
        .clone();
    turn_done(&h, &first).await;
    let done = rpc(
        &h.client,
        "session.rewindFiles",
        json!({"sessionId":h.session_id,"turnId":first}),
    )
    .await
    .unwrap();
    assert_eq!(done["canRewind"], false);
    assert_eq!(done["skipped"], 1);
    assert_eq!(done["filesChanged"], json!(["notes.txt"]));
    assert!(done.get("insertions").is_none() && done.get("deletions").is_none());
    assert_eq!(
        std::fs::read_to_string(h.root.path().join("notes.txt")).unwrap(),
        "changed\n"
    );
    let events = h.events().await;
    let turn = events
        .iter()
        .rev()
        .find(|event| event["event"]["type"] == "turn_started")
        .unwrap()["turnId"]
        .clone();
    let events = turn_done(&h, &turn).await;
    let output = events
        .iter()
        .find(|event| event["turnId"] == turn && event["event"]["type"] == "command_output")
        .unwrap()["event"]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(done["error"], output);
    assert!(output.starts_with("No files were confirmed restored. Claude Code skipped 1 file"));
    for reason in [
        "symlink, hard link, or other non-regular file",
        "parent now resolves to a different directory",
        "link in a directory writable by sandboxed commands",
        "backup cannot be read safely",
    ] {
        assert!(output.contains(reason), "{output}");
    }
    assert!(events.iter().any(|event| event["turnId"] == turn
        && event["event"]["type"] == "turn_completed"
        && event["event"]["status"] == "failed"));

    let extra = h.root.path().join("extra.txt");
    std::fs::write(&extra, "other change\n").unwrap();
    let partial = rpc(
        &h.client,
        "session.rewindFiles",
        json!({"sessionId":h.session_id,"turnId":first}),
    )
    .await
    .unwrap();
    assert_eq!(partial["canRewind"], true);
    assert_eq!(partial["skipped"], 1);
    assert_eq!(partial["filesChanged"], json!(["notes.txt", "extra.txt"]));
    assert!(partial.get("insertions").is_none() && partial.get("deletions").is_none());
    assert_eq!(std::fs::read_to_string(extra).unwrap(), "original\n");
    let partial_output = h.events().await[events.len()..]
        .iter()
        .find(|event| event["event"]["type"] == "command_output")
        .unwrap()["event"]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(partial_output.starts_with("Claude Code skipped 1 file"));
    assert!(!partial_output.contains("extra.txt"));
    let _ = rpc(&h.client, "agentd.shutdown", json!({})).await;
    let _ = timeout(Duration::from_secs(5), h.child.wait()).await;
}

#[tokio::test]
async fn a_checkpoint_requires_its_own_working_directory_after_multiple_changes() {
    use std::fs;

    let mut h = Harness::new().await;
    let workspace = h.root.path().canonicalize().unwrap();
    let original = workspace.as_path();
    let other = original.join("other");
    let current = original.join("current");
    for (folder, content) in [
        (original, "first file"),
        (other.as_path(), "second file"),
        (current.as_path(), "third file"),
    ] {
        fs::create_dir_all(folder).unwrap();
        fs::write(folder.join("notes.txt"), content).unwrap();
    }
    let first = rpc(
        &h.client,
        "turn.start",
        json!({"sessionId":h.session_id,"prompt":"Write the notes"}),
    )
    .await
    .unwrap()["turnId"]
        .clone();
    turn_done(&h, &first).await;
    rpc(
        &h.client,
        "session.changeDirectory",
        json!({"sessionId":h.session_id,"path":other}),
    )
    .await
    .unwrap();
    let second = rpc(
        &h.client,
        "turn.start",
        json!({"sessionId":h.session_id,"prompt":"Write more notes"}),
    )
    .await
    .unwrap()["turnId"]
        .clone();
    turn_done(&h, &second).await;
    rpc(
        &h.client,
        "session.changeDirectory",
        json!({"sessionId":h.session_id,"path":current}),
    )
    .await
    .unwrap();
    for method in ["session.close", "session.open"] {
        rpc(&h.client, method, json!({"sessionId":h.session_id}))
            .await
            .unwrap();
    }

    for legacy_binding in [false, true] {
        if legacy_binding {
            let binding = fs::read_dir(original.join("state/directory-bindings"))
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .path();
            let mut saved: Value = serde_json::from_slice(&fs::read(&binding).unwrap()).unwrap();
            assert!(
                saved
                    .as_object_mut()
                    .unwrap()
                    .remove("claude_turn_workspaces")
                    .is_some()
            );
            fs::write(binding, serde_json::to_vec(&saved).unwrap()).unwrap();
        }
        for (turn, workspace) in [(&first, original), (&second, other.as_path())] {
            for dry_run in [true, false] {
                let reply = rpc(
                    &h.client,
                    "session.rewindFiles",
                    json!({"sessionId":h.session_id,"turnId":turn,"dryRun":dry_run}),
                )
                .await
                .unwrap();
                assert_eq!(reply["canRewind"], false);
                assert_eq!(reply["requiredWorkspacePath"], json!(workspace));
                assert_eq!(
                    reply["error"],
                    format!(
                        "This message was sent in {}. Return to that folder to restore its files.",
                        workspace.display()
                    )
                );
                assert_eq!(reply["filesChanged"], json!([]));
                assert!(reply.get("insertions").is_none() && reply.get("deletions").is_none());
            }
        }
    }
    assert!(
        h.frames()
            .iter()
            .all(|frame| frame["request"]["subtype"] != "rewind_files")
    );
    assert_eq!(
        fs::read_to_string(current.join("notes.txt")).unwrap(),
        "third file"
    );

    rpc(
        &h.client,
        "session.changeDirectory",
        json!({"sessionId":h.session_id,"path":original}),
    )
    .await
    .unwrap();
    let reply = rpc(
        &h.client,
        "session.rewindFiles",
        json!({"sessionId":h.session_id,"turnId":first}),
    )
    .await
    .unwrap();
    assert_eq!(reply["canRewind"], true);
    assert_eq!(reply["filesChanged"], json!(["notes.txt"]));
    assert_eq!(
        fs::read_to_string(original.join("notes.txt")).unwrap(),
        "original\n"
    );
    assert_eq!(
        fs::read_to_string(other.join("notes.txt")).unwrap(),
        "second file"
    );
    let _ = rpc(&h.client, "agentd.shutdown", json!({})).await;
    let _ = timeout(Duration::from_secs(5), h.child.wait()).await;
}

#[tokio::test]
async fn a_message_without_a_checkpoint_a_running_turn_and_a_prompt_are_refused() {
    let mut h = Harness::new().await;
    let first = rpc(
        &h.client,
        "turn.start",
        json!({"sessionId":h.session_id,"prompt":"Write the notes"}),
    )
    .await
    .unwrap()["turnId"]
        .clone();
    turn_done(&h, &first).await;
    let second = rpc(
        &h.client,
        "turn.start",
        json!({"sessionId":h.session_id,"prompt":"Explain it"}),
    )
    .await
    .unwrap()["turnId"]
        .clone();
    turn_done(&h, &second).await;
    // No checkpoint for it: a preview says so, and a restore fails rather
    // than answering as if it had restored; no turn is recorded.
    let before = h.events().await.len();
    let none = rpc(
        &h.client,
        "session.rewindFiles",
        json!({"sessionId":h.session_id,"turnId":second,"dryRun":true}),
    )
    .await
    .unwrap();
    assert_eq!(none["canRewind"], false);
    assert_eq!(none["error"], "No file checkpoint found for this message.");
    let refused = rpc(
        &h.client,
        "session.rewindFiles",
        json!({"sessionId":h.session_id,"turnId":second}),
    )
    .await
    .unwrap_err();
    assert!(
        refused.contains("No file checkpoint found for this message."),
        "{refused}"
    );
    assert!(
        !h.events().await[before..]
            .iter()
            .any(|event| event["event"]["type"] == "turn_started")
    );

    let slow = rpc(
        &h.client,
        "turn.start",
        json!({"sessionId":h.session_id,"prompt":"slow work"}),
    )
    .await
    .unwrap()["turnId"]
        .clone();
    let busy = rpc(
        &h.client,
        "session.rewindFiles",
        json!({"sessionId":h.session_id,"turnId":first,"dryRun":true}),
    )
    .await
    .unwrap_err();
    assert!(busy.contains("Wait for the turn to end"), "{busy}");
    turn_done(&h, &slow).await;

    let prompt = rpc(
        &h.client,
        "turn.start",
        json!({"sessionId":h.session_id,"prompt":"/rewind"}),
    )
    .await
    .unwrap_err();
    assert!(prompt.contains("not a prompt"), "{prompt}");
    let _ = rpc(&h.client, "agentd.shutdown", json!({})).await;
    let _ = timeout(Duration::from_secs(5), h.child.wait()).await;
}
