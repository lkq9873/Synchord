//! A Muse Code conversation taken back to before a message: Muse Code goes
//! back in a session of its own, and the conversation moves onto it. A
//! stand-in keeps its sessions as Muse Code 1.4.25 does; no model.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};

struct Service {
    _child: Child,
    rpc: RpcClient,
}

impl Service {
    fn start(home: &Path) -> Self {
        let stand_in = home.join("muse");
        if !stand_in.exists() {
            std::fs::write(&stand_in, include_str!("fixtures/muse-rewind.py")).unwrap();
            std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::create_dir(home.join("work")).unwrap();
        }
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", home)
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("SYNCHORD_STATE_DIR", home.join("state"))
            .env("SYNCHORD_MUSE_PATH", &stand_in)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (rpc, mut inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        tokio::spawn(async move { while inbox.recv().await.is_some() {} });
        Self { _child: child, rpc }
    }

    async fn try_call(&self, method: &str, params: Value) -> Result<Value, String> {
        timeout(Duration::from_secs(60), self.rpc.call(method, params))
            .await
            .unwrap_or_else(|_| panic!("{method} was not answered"))
            .map_err(|error| error.to_string())
    }

    async fn call(&self, method: &str, params: Value) -> Value {
        self.try_call(method, params)
            .await
            .unwrap_or_else(|error| panic!("{method}: {error}"))
    }

    async fn create(&self, home: &Path) -> Value {
        self.call(
            "session.create",
            json!({"agent":"muse","workspacePath":home.join("work"),"transport":"msp"}),
        )
        .await["snapshot"]
            .clone()
    }

    async fn start_turn(&self, session: &Value, prompt: &str) -> Value {
        self.call("turn.start", json!({"sessionId":session,"prompt":prompt}))
            .await["turnId"]
            .clone()
    }

    async fn idle(&self, session: &Value) {
        for _ in 0..500 {
            let view = self
                .call("session.snapshot", json!({"sessionId":session}))
                .await;
            if view["runtime"] == "ready" {
                return;
            }
            sleep(Duration::from_millis(10)).await;
        }
        panic!("the turn did not end");
    }

    async fn turn(&self, session: &Value, prompt: &str) -> Value {
        let turn = self.start_turn(session, prompt).await;
        self.idle(session).await;
        turn
    }

    async fn events(&self, session: &Value) -> Vec<Value> {
        self.call("session.events", json!({"sessionId":session,"afterSeq":0}))
            .await["events"]
            .as_array()
            .unwrap()
            .clone()
    }

    /// The messages the conversation went back to before, in order.
    async fn rewinds(&self, session: &Value) -> Vec<Value> {
        self.events(session)
            .await
            .iter()
            .filter(|event| event["event"]["type"] == "conversation_rewound")
            .map(|event| event["event"]["to_before"].clone())
            .collect()
    }

    async fn rewind(&self, session: &Value, turn: &Value) -> Result<Value, String> {
        self.try_call(
            "session.rewindConversation",
            json!({"sessionId":session,"turnId":turn}),
        )
        .await
    }

    async fn stop(mut self) {
        let _ = self.try_call("agentd.shutdown", json!({})).await;
        let _ = timeout(Duration::from_secs(20), self._child.wait()).await;
    }
}

/// The stand-in's sessions.
fn sessions(home: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(home.join("muse-sessions.json")).unwrap()).unwrap()
}

/// The native session the conversation is in, as the service saved it.
fn native(home: &Path, session: &Value) -> String {
    let state: Value =
        serde_json::from_slice(&std::fs::read(home.join("state/state.json")).unwrap()).unwrap();
    state["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|saved| &saved["sessionId"] == session)
        .unwrap()["nativeSessionId"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// The messages a native session holds.
fn words(home: &Path, native: &str) -> Vec<String> {
    sessions(home)[native]["units"]
        .as_array()
        .unwrap()
        .iter()
        .map(|unit| unit["words"].as_str().unwrap().to_owned())
        .collect()
}

fn record(home: &Path) -> PathBuf {
    let directory = home.join("state/muse-rewinds");
    let mut files = std::fs::read_dir(&directory).unwrap();
    let file = files.next().unwrap().unwrap().path();
    assert!(files.next().is_none());
    file
}

#[tokio::test]
async fn a_conversation_goes_back_on_a_branch_and_goes_on_there() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let service = Service::start(home);
    let snapshot = service.create(home).await;
    let session = snapshot["sessionId"].clone();
    assert_eq!(snapshot["rewindsConversation"], true);
    assert!(
        snapshot["commands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|command| command["name"] == "rewind"
                && command["action"]["type"] == "rewind_conversation")
    );
    let first = service.turn(&session, "one").await;
    let second = service.turn(&session, "  two\n\nlines ").await;
    service.turn(&session, "three").await;
    let source = native(home, &session);
    service
        .call(
            "session.update",
            json!({"sessionId":session,"title":"My Own Name"}),
        )
        .await;
    for _ in 0..200 {
        if sessions(home)[&source]["origin"] == "custom" {
            break;
        }
        sleep(Duration::from_millis(10)).await;
    }

    let rewound = service.rewind(&session, &second).await.unwrap();
    assert_eq!(rewound["prefill"], "  two\n\nlines ");
    assert_eq!(
        service.rewinds(&session).await,
        std::slice::from_ref(&second)
    );
    let branch = native(home, &session);
    assert_ne!(branch, source);
    assert_eq!(words(home, &branch), ["one"]);
    // What it left is as it was, and the name it was given goes along.
    assert_eq!(words(home, &source), ["one", "  two\n\nlines ", "three"]);
    assert_eq!(sessions(home)[&branch]["name"], "my own name");
    service.turn(&session, "four").await;
    assert_eq!(words(home, &branch), ["one", "four"]);

    // History has it once: the session it left is its own.
    let listed = service
        .call("nativeHistory.list", json!({"agent":"muse"}))
        .await["sessions"]
        .clone();
    let rows: Vec<_> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["identity"]["nativeSessionId"].clone(),
                row["importedSessionId"].clone(),
            )
        })
        .collect();
    assert_eq!(rows, [(json!(branch), session.clone())]);
    let imported = service
        .call(
            "nativeHistory.import",
            json!({"identity":{"agent":"muse","transport":"msp","nativeSessionId":source}}),
        )
        .await;
    assert_eq!(imported["alreadyImported"], true);
    assert_eq!(imported["session"]["sessionId"], session);

    // Opened again by a later service it is still on the branch, and goes
    // back once more, to before its first message.
    service
        .call("session.close", json!({"sessionId":session}))
        .await;
    service.stop().await;
    let service = Service::start(home);
    service
        .call("session.open", json!({"sessionId":session}))
        .await;
    assert_eq!(native(home, &session), branch);
    assert_eq!(
        service.rewinds(&session).await,
        std::slice::from_ref(&second)
    );
    let again = service.rewind(&session, &first).await.unwrap();
    assert_eq!(again["prefill"], "one");
    assert_eq!(service.rewinds(&session).await, [second.clone(), first]);
    let last = native(home, &session);
    assert!(words(home, &last).is_empty());
    service.turn(&session, "afresh").await;
    assert_eq!(words(home, &last), ["afresh"]);
    // A message gone back to before is no longer one to go back to.
    let error = service.rewind(&session, &second).await.unwrap_err();
    assert!(error.contains("earlier rewind"), "{error}");

    // Deleted, the conversation claims nothing of Muse Code's.
    let kept = record(home);
    service
        .call("session.close", json!({"sessionId":session}))
        .await;
    service
        .call("session.delete", json!({"sessionId":session}))
        .await;
    assert!(!kept.exists());
    let listed = service
        .call("nativeHistory.list", json!({"agent":"muse"}))
        .await;
    assert_eq!(listed["sessions"].as_array().unwrap().len(), 3);
    service.stop().await;
}

#[tokio::test]
async fn a_message_a_branch_was_given_is_told_by_every_message_in_turn() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let service = Service::start(home);
    let session = service.create(home).await["sessionId"].clone();
    service.turn(&session, "go on").await;
    // Stopped: Muse Code's conversation holds it all the same.
    let stopped = service.start_turn(&session, "hold").await;
    service
        .call("turn.cancel", json!({"sessionId":session,"turnId":stopped}))
        .await;
    service.idle(&session).await;
    let again = service.turn(&session, "go on").await;
    let last = service.turn(&session, "last").await;
    service.rewind(&session, &last).await.unwrap();
    let branch = native(home, &session);
    assert_eq!(words(home, &branch), ["go on", "hold", "go on"]);
    service.turn(&session, "here").await;

    // Given to the branch under another name, and the same words as one
    // before it.
    service.rewind(&session, &again).await.unwrap();
    let second = native(home, &session);
    assert_eq!(words(home, &second), ["go on", "hold"]);

    // Muse Code's messages no longer read as the record does: none is told.
    let mut changed = sessions(home);
    changed[&second]["units"][1]["words"] = json!("something else");
    std::fs::write(
        home.join("muse-sessions.json"),
        serde_json::to_vec(&changed).unwrap(),
    )
    .unwrap();
    let error = service.rewind(&session, &stopped).await.unwrap_err();
    assert!(error.contains("for sure"), "{error}");
    assert_eq!(native(home, &session), second);
    assert_eq!(service.rewinds(&session).await, [last, again]);
    service.turn(&session, "goes on").await;
    assert_eq!(words(home, &second), ["go on", "something else", "goes on"]);
    service.stop().await;
}

#[tokio::test]
async fn what_a_kept_command_printed_is_said_to_be_gone_once() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let service = Service::start(home);
    let session = service.create(home).await["sessionId"].clone();
    let first = service.turn(&session, "one").await;
    let command = service.turn(&session, "!echo printed").await;
    let second = service.turn(&session, "two").await;
    let third = service.turn(&session, "three").await;
    let notices = async || {
        service
            .events(&session)
            .await
            .iter()
            .filter(|event| event["event"]["type"] == "notice")
            .map(|event| event["event"]["text"].as_str().unwrap().to_owned())
            .filter(|text| text.contains("did not take along what the ! commands above printed"))
            .count()
    };
    // A command is no message to go back to before.
    let error = service.rewind(&session, &command).await.unwrap_err();
    assert!(error.contains("was a command"), "{error}");
    assert_eq!(notices().await, 0);

    service.rewind(&session, &third).await.unwrap();
    assert_eq!(words(home, &native(home, &session)), ["one", "two"]);
    assert_eq!(notices().await, 1);
    // Its output is gone from the branch already; a new one's would go too.
    service.rewind(&session, &second).await.unwrap();
    assert_eq!(notices().await, 1);
    service.turn(&session, "!echo printed again").await;
    let fourth = service.turn(&session, "four").await;
    service.rewind(&session, &fourth).await.unwrap();
    assert_eq!(notices().await, 2);
    // None of them kept.
    service.rewind(&session, &first).await.unwrap();
    assert_eq!(notices().await, 2);
    assert!(words(home, &native(home, &session)).is_empty());
    service.stop().await;
}

#[tokio::test]
async fn nothing_moves_where_muse_code_cannot_go_back() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let service = Service::start(home);
    let session = service.create(home).await["sessionId"].clone();
    let first = service.turn(&session, "one").await;
    let source = native(home, &session);

    let held = service.start_turn(&session, "hold").await;
    let error = service.rewind(&session, &first).await.unwrap_err();
    assert!(error.contains("Wait for the turn to end"), "{error}");
    service
        .call("turn.cancel", json!({"sessionId":session,"turnId":held}))
        .await;
    service.idle(&session).await;

    let mut changed = sessions(home);
    changed[&source]["goal"] = json!(true);
    std::fs::write(
        home.join("muse-sessions.json"),
        serde_json::to_vec(&changed).unwrap(),
    )
    .unwrap();
    let error = service.rewind(&session, &first).await.unwrap_err();
    assert!(error.contains("has had a goal"), "{error}");
    let error = service
        .rewind(&session, &json!("not-a-turn"))
        .await
        .unwrap_err();
    assert!(error.contains("not part of this conversation"), "{error}");
    assert_eq!(sessions(home).as_object().unwrap().len(), 1);
    assert_eq!(native(home, &session), source);
    assert!(service.rewinds(&session).await.is_empty());
    assert!(!home.join("state/muse-rewinds").exists());

    // A host without it offers none of it.
    std::fs::write(home.join("no-rewind"), "").unwrap();
    let other = service.create(home).await;
    assert_ne!(other["rewindsConversation"], true);
    assert!(
        !other["commands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|command| command["name"] == "rewind")
    );
    service.stop().await;
}

#[tokio::test]
async fn a_conversation_goes_on_where_it_was_when_its_branch_does_not_open() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let service = Service::start(home);
    let session = service.create(home).await["sessionId"].clone();
    service.turn(&session, "one").await;
    let second = service.turn(&session, "two").await;
    let source = native(home, &session);
    std::fs::write(home.join("refuse-branch"), "").unwrap();
    let error = service.rewind(&session, &second).await.unwrap_err();
    assert!(
        error.contains("so the conversation continues where it was: ")
            && error.contains("the branch cannot be loaded"),
        "{error}"
    );
    assert_eq!(native(home, &session), source);
    assert!(service.rewinds(&session).await.is_empty());
    service.turn(&session, "three").await;
    assert_eq!(words(home, &source), ["one", "two", "three"]);

    std::fs::remove_file(home.join("refuse-branch")).unwrap();
    service.rewind(&session, &second).await.unwrap();
    assert_eq!(words(home, &native(home, &session)), ["one"]);
    assert_eq!(service.rewinds(&session).await, [second]);
    // The branch that never opened is no conversation of its own in History.
    let listed = service
        .call("nativeHistory.list", json!({"agent":"muse"}))
        .await;
    assert_eq!(listed["sessions"].as_array().unwrap().len(), 1, "{listed}");
    service.stop().await;
}

#[tokio::test]
async fn a_rewind_its_service_did_not_live_to_record_is_recorded_when_it_opens() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let service = Service::start(home);
    let session = service.create(home).await["sessionId"].clone();
    service.turn(&session, "one").await;
    let second = service.turn(&session, "two").await;
    service.rewind(&session, &second).await.unwrap();
    let branch = native(home, &session);
    let third = service.turn(&session, "three").await;
    service
        .call("session.close", json!({"sessionId":session}))
        .await;
    service.stop().await;

    // As the files were between moving onto the branch and saying so.
    let kept = record(home);
    let mut steps: Value = serde_json::from_slice(&std::fs::read(&kept).unwrap()).unwrap();
    assert_eq!(steps["steps"][0]["to"], json!(branch));
    steps["steps"][0]["toBefore"] = third.clone();
    std::fs::write(&kept, serde_json::to_vec(&steps).unwrap()).unwrap();
    let service = Service::start(home);
    let opened = service
        .call("session.open", json!({"sessionId":session}))
        .await;
    assert_eq!(opened["nativeResumed"], true);
    assert_eq!(
        service.rewinds(&session).await,
        [second.clone(), third.clone()]
    );
    // Once.
    service
        .call("session.close", json!({"sessionId":session}))
        .await;
    service
        .call("session.open", json!({"sessionId":session}))
        .await;
    assert_eq!(service.rewinds(&session).await, [second, third]);
    service.stop().await;
}

#[tokio::test]
async fn a_conversation_that_went_back_forks_from_any_message_it_has() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let service = Service::start(home);
    let session = service.create(home).await["sessionId"].clone();
    let mut turns = Vec::new();
    for prompt in ["A", "B", "C", "D"] {
        turns.push(service.turn(&session, prompt).await);
    }
    service.rewind(&session, &turns[3]).await.unwrap();
    let branch = native(home, &session);
    service.turn(&session, "E").await;
    // Muse Code refuses a cut at any turn the branch was given but its last.
    for (turn, expected) in [
        (&turns[0], vec!["A"]),
        (&turns[1], vec!["A", "B"]),
        (&turns[2], vec!["A", "B", "C"]),
    ] {
        let forked = service
            .call("session.fork", json!({"sessionId":session,"turnId":turn}))
            .await["session"]["sessionId"]
            .clone();
        assert_eq!(words(home, &native(home, &forked)), expected);
        let prompts: Vec<_> = service
            .events(&forked)
            .await
            .iter()
            .filter(|event| event["event"]["type"] == "turn_started")
            .map(|event| event["event"]["prompt"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(prompts, expected);
        // And goes on as a conversation of its own.
        service
            .call("session.open", json!({"sessionId":forked}))
            .await;
        service.turn(&forked, "on").await;
        assert_eq!(words(home, &native(home, &forked)).last().unwrap(), "on");
    }
    assert_eq!(native(home, &session), branch);
    assert_eq!(words(home, &branch), ["A", "B", "C", "E"]);
    service.stop().await;
}
