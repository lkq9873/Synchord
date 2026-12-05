//! A picture sent with a turn is kept with the conversation, and the turn's
//! record names it, so the message that sent it can show it: through
//! production dispatch and the durable store, against a stand-in MSP peer that
//! runs no model. One sent with a turn that does not start is taken back.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::connect_rpc;
use tokio::{process::Command, time::timeout};

// One-pixel PNG.
const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aEVEAAAAASUVORK5CYII=";

/// Answers each turn with `done`; a turn that says `wait` takes a while.
const MUSE: &str = r#"#!/usr/bin/python3
import json, sys, threading, time, uuid
# Synchord asks for a conversation's title in a Muse host of its own, started
# with --disable-shell (muse_title.rs); this stand-in serves conversations.
if '--disable-shell' in sys.argv: sys.exit(0)
lock = threading.Lock()
def emit(value):
    with lock: print(json.dumps(value), flush=True)
def reply(frame, value): emit({'jsonrpc':'2.0', 'id':frame['id'], 'result':value})
def complete(turn, prompt):
    if 'wait' in prompt: time.sleep(1.2)
    emit({'jsonrpc':'2.0', 'method':'turn/completed', 'params':{'sessionId':'picture-session', 'turnId':turn, 'terminal':'completed'}})
if '--version' in sys.argv:
    print('fixture 1.4.2'); sys.exit(0)
for line in sys.stdin:
    q=json.loads(line); m=q.get('method'); p=q.get('params',{})
    if m=='initialize': reply(q, {'schema':{'version':1}, 'serverInfo':{'version':'1.4.2'}})
    elif m=='model/list': reply(q, {'models':[{'modelId':'fixture'}]})
    elif m=='session/start': reply(q, {'session':{'sessionId':'picture-session', 'modelId':'fixture', 'approvalMode':{'mode':'allowAll'}}})
    elif m=='turn/start':
        turn=str(uuid.uuid4()); reply(q, {'turnId':turn})
        prompt=' '.join(b.get('text','') for b in p.get('input',[]))
        threading.Thread(target=complete,args=(turn,prompt),daemon=True).start()
    elif 'id' in q: reply(q,{})
"#;

#[tokio::test]
async fn a_sent_picture_is_kept_for_its_message_and_taken_back_when_its_turn_does_not_start() {
    let root = tempfile::tempdir().unwrap();
    let muse = root.path().join("muse");
    std::fs::write(&muse, MUSE).unwrap();
    std::fs::set_permissions(&muse, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root.path())
        .env("SYNCHORD_STATE_DIR", root.path().join("state"))
        .env("SYNCHORD_MUSE_PATH", &muse)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (client, mut inbox) =
        connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    tokio::spawn(async move { while inbox.recv().await.is_some() {} });
    let try_call = |method: &'static str, params: Value| {
        let client = client.clone();
        async move {
            timeout(Duration::from_secs(20), client.call(method, params))
                .await
                .unwrap()
        }
    };
    let workspace = root.path().join("ws");
    std::fs::create_dir(&workspace).unwrap();
    let session = try_call(
        "session.create",
        json!({"workspacePath": workspace, "agent": "muse", "transport": "msp"}),
    )
    .await
    .unwrap()["snapshot"]["sessionId"]
        .clone();
    let picture = |name: &str| json!({"type": "image", "name": name, "media_type": "image/png", "data_base64": PNG});
    // The conversation's events once `count` turns have ended.
    let events_after = |count: usize| {
        let try_call = &try_call;
        let session = session.clone();
        async move {
            timeout(Duration::from_secs(20), async {
                loop {
                    let events = try_call(
                        "session.events",
                        json!({"sessionId": session, "afterSeq": 0}),
                    )
                    .await
                    .unwrap()["events"]
                        .as_array()
                        .unwrap()
                        .clone();
                    let ended = events
                        .iter()
                        .filter(|event| event["event"]["type"] == "turn_completed")
                        .count();
                    if ended >= count {
                        return events;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            })
            .await
            .expect("the turns end")
        }
    };
    // The pictures this conversation keeps, as files.
    let kept = || {
        std::fs::read_dir(root.path().join("state/tool-images"))
            .into_iter()
            .flatten()
            .flatten()
            .flat_map(|session| {
                std::fs::read_dir(session.path())
                    .into_iter()
                    .flatten()
                    .flatten()
            })
            .filter(|file| {
                file.path()
                    .extension()
                    .is_some_and(|extension| extension == "image")
            })
            .count()
    };

    // A turn that takes a while, with a picture and some notes.
    let first = try_call(
        "turn.start",
        json!({"sessionId": session, "prompt": "wait, then look at these", "attachments": [
            picture("dot.png"),
            {"type": "text", "name": "notes.md", "media_type": "text/markdown", "text": "context"},
        ]}),
    )
    .await
    .unwrap()["turnId"]
        .clone();
    assert_eq!(kept(), 1);
    // One sent while that turn runs is refused, and its picture is not kept.
    let refused = try_call(
        "turn.start",
        json!({"sessionId": session, "prompt": "and this", "attachments": [picture("late.png")]}),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(refused.contains("already running"), "{refused}");
    assert_eq!(kept(), 1);

    let events = events_after(1).await;
    let started = events
        .iter()
        .find(|event| event["turnId"] == first && event["event"]["type"] == "turn_started")
        .expect("the turn's start is recorded");
    let attachments = started["event"]["attachments"].as_array().unwrap();
    assert_eq!(attachments.len(), 2, "{started}");
    assert_eq!(attachments[0]["name"], "dot.png");
    let image = &attachments[0]["image"];
    assert_eq!(image["type"], "stored", "{started}");
    assert_eq!(image["mimeType"], "image/png");
    assert_eq!(image["byteLen"], attachments[0]["sizeBytes"]);
    // Notes are not a picture: the record says nothing of one.
    assert!(attachments[1].get("image").is_none(), "{started}");
    // Read as a tool's image is, by its id: the journal holds no bytes.
    let read = try_call(
        "session.readToolImage",
        json!({"sessionId": session, "imageId": image["imageId"]}),
    )
    .await
    .unwrap();
    assert_eq!(read["dataBase64"], PNG);
    assert!(!started.to_string().contains(PNG));

    // The next turn's picture is its own.
    try_call(
        "turn.start",
        json!({"sessionId": session, "prompt": "one more", "attachments": [picture("again.png")]}),
    )
    .await
    .unwrap();
    let events = events_after(2).await;
    let ids: Vec<_> = events
        .iter()
        .filter(|event| event["event"]["type"] == "turn_started")
        .map(|event| event["event"]["attachments"][0]["image"]["imageId"].clone())
        .collect();
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
    assert_eq!(kept(), 2);

    // Gone with the conversation.
    try_call("session.close", json!({"sessionId": session}))
        .await
        .unwrap();
    try_call("session.delete", json!({"sessionId": session}))
        .await
        .unwrap();
    assert_eq!(kept(), 0);
    let _ = timeout(
        Duration::from_secs(5),
        client.call("agentd.shutdown", json!({})),
    )
    .await;
    let _ = timeout(Duration::from_secs(3), child.wait()).await;
}
