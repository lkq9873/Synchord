//! A project's other folders reach Muse Code with a new conversation, as
//! Codex 17 froze them for it. Grok Build 1.0.70 rejects
//! `additionalDirectories`, so that open omits them. Held through the
//! production session with each Agent's stand-in; no account, no model.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, path::Path, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
}

impl Harness {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        for name in ["workspace", "docs", "tools"] {
            std::fs::create_dir(root.path().join(name)).unwrap();
        }
        for (name, source) in [
            ("muse", include_str!("fixtures/muse-goal.py")),
            ("grok", include_str!("fixtures/grok-titles.py")),
        ] {
            let path = root.path().join(name);
            std::fs::write(&path, source).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        Self::spawn(root).await
    }

    async fn spawn(root: tempfile::TempDir) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_MUSE_PATH", root.path().join("muse"))
            .env("SYNCHORD_GROK_PATH", root.path().join("grok"))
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

    /// A second service on the same state: the conversations are resumed.
    async fn restart(mut self) -> Self {
        let _ = timeout(
            Duration::from_secs(5),
            rpc(&self.client, "agentd.shutdown", json!({})),
        )
        .await;
        let _ = timeout(Duration::from_secs(5), self.child.wait()).await;
        let Harness {
            root,
            child,
            client,
        } = self;
        drop((child, client));
        Self::spawn(root).await
    }

    fn folder(&self, name: &str) -> String {
        self.root.path().join(name).to_string_lossy().into_owned()
    }

    /// A project of three folders, the first its conversations' own.
    async fn project(&self) {
        rpc(
            &self.client,
            "project.add",
            json!({"workspacePath": self.folder("workspace"), "name": "Three folders",
                "folders": [self.folder("workspace"), self.folder("docs"), self.folder("tools")]}),
        )
        .await;
    }

    async fn create(&self, agent: &str) -> Value {
        let mut params = json!({"workspacePath": self.folder("workspace"), "agent": agent});
        // Muse Code's route is named: it has had more than one.
        if agent == "muse" {
            params["transport"] = json!("msp");
        }
        let created = rpc(&self.client, "session.create", params).await;
        created["snapshot"]["sessionId"].clone()
    }

    async fn turn(&self, session: &Value, prompt: &str) {
        let started = rpc(
            &self.client,
            "turn.start",
            json!({"sessionId": session, "prompt": prompt}),
        )
        .await;
        timeout(Duration::from_secs(10), async {
            loop {
                let events = rpc(
                    &self.client,
                    "session.events",
                    json!({"sessionId": session, "afterSeq": 0}),
                )
                .await;
                if events["events"].as_array().unwrap().iter().any(|event| {
                    event["turnId"] == started["turnId"]
                        && event["event"]["type"] == "turn_completed"
                }) {
                    break;
                }
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("the turn {prompt:?} did not end"));
    }

    /// What Muse's stand-in was asked, by method.
    fn muse_asked(&self, method: &str) -> Vec<Value> {
        lines(&self.root.path().join("calls.jsonl"))
            .into_iter()
            .filter(|call| call["request"]["method"] == method)
            .map(|call| call["request"]["params"].clone())
            .collect()
    }
}

fn lines(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Value {
    timeout(Duration::from_secs(20), client.call(method, params))
        .await
        .unwrap_or_else(|_| panic!("{method} timed out"))
        .unwrap_or_else(|error| panic!("{method} failed: {error}"))
}

#[tokio::test]
async fn muse_code_is_given_the_projects_folders_at_its_start_and_again_after_a_resume() {
    let h = Harness::new().await;
    h.project().await;
    let session = h.create("muse").await;
    let roots = json!([h.folder("workspace"), h.folder("docs"), h.folder("tools")]);

    // The session's root set, the workspace first, as it names it already.
    let started = h.muse_asked("session/start");
    assert_eq!(started.len(), 1);
    assert_eq!(started[0]["workspaceRoot"], json!(h.folder("workspace")));
    assert_eq!(started[0]["workspaceRoots"], roots);

    // A session started with them is not told again with each turn.
    h.turn(&session, "first").await;
    assert!(
        h.muse_asked("turn/start")[0]
            .get("workspaceRoots")
            .is_none()
    );

    // `session/resume` admits no roots: the next turn names them, once.
    std::fs::remove_dir(h.root.path().join("tools")).unwrap();
    let h = h.restart().await;
    rpc(&h.client, "session.open", json!({"sessionId": session})).await;
    assert!(
        h.muse_asked("session/resume")[0]
            .get("workspaceRoots")
            .is_none()
    );
    h.turn(&session, "second").await;
    h.turn(&session, "third").await;
    let turns = h.muse_asked("turn/start");
    assert_eq!(turns.len(), 3);
    // A folder gone since is left out: Muse refuses a turn for one missing root.
    assert_eq!(
        turns[1]["workspaceRoots"],
        json!([h.folder("workspace"), h.folder("docs")])
    );
    assert!(turns[2].get("workspaceRoots").is_none());
}

#[tokio::test]
async fn a_conversation_of_one_folder_names_no_other_root_to_muse_code() {
    let h = Harness::new().await;
    let session = h.create("muse").await;
    h.turn(&session, "first").await;
    assert!(
        h.muse_asked("session/start")[0]
            .get("workspaceRoots")
            .is_none()
    );
    let h = h.restart().await;
    rpc(&h.client, "session.open", json!({"sessionId": session})).await;
    h.turn(&session, "second").await;
    // Fresh, it names nothing beyond its folder. Reopened, its next turn names
    // the set again -- the workspace alone, by its real path -- as Muse Code
    // resumes with the latest set it recorded (muse_directories.rs).
    let turns = h.muse_asked("turn/start");
    assert_eq!(turns.len(), 2);
    assert!(turns[0].get("workspaceRoots").is_none());
    let real = std::fs::canonicalize(h.folder("workspace")).unwrap();
    assert_eq!(turns[1]["workspaceRoots"], json!([real.to_string_lossy()]));
}

#[tokio::test]
async fn grok_build_opens_a_multi_folder_project_without_naming_the_others() {
    let h = Harness::new().await;
    h.project().await;
    let session = h.create("grok").await;
    let new = lines(&h.root.path().join("grok-new.jsonl"));
    assert_eq!(new.len(), 1);
    assert_eq!(new[0]["cwd"], json!(h.folder("workspace")));
    // 1.0.70 rejects the field on session/new, session/load and session/resume.
    assert!(new[0].get("additionalDirectories").is_none());

    let h = h.restart().await;
    rpc(&h.client, "session.open", json!({"sessionId": session})).await;
    let loaded = lines(&h.root.path().join("grok-load.jsonl"));
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0]["cwd"], json!(h.folder("workspace")));
    assert_eq!(loaded[0]["sessionId"], json!("grok-title-1"));
    assert!(loaded[0].get("additionalDirectories").is_none());
}

#[tokio::test]
async fn a_conversation_of_one_folder_gives_grok_build_none() {
    let h = Harness::new().await;
    let session = h.create("grok").await;
    let new = lines(&h.root.path().join("grok-new.jsonl"));
    assert!(new[0].get("additionalDirectories").is_none());

    let h = h.restart().await;
    rpc(&h.client, "session.open", json!({"sessionId": session})).await;
    let loaded = lines(&h.root.path().join("grok-load.jsonl"));
    assert_eq!(loaded.len(), 1);
    assert!(loaded[0].get("additionalDirectories").is_none());
}
