//! A foreign Windows `.claude` store stays immutable; the copy lives locally.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{path::Path, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbox, connect_rpc};
use tokio::process::{Child, Command};

const DESKTOP_ID: &str = "550e8400-e29b-41d4-a716-446655440001";
const LOCAL_ID: &str = "550e8400-e29b-41d4-a716-446655440002";
const SSH_ID: &str = "550e8400-e29b-41d4-a716-446655440003";

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    rpc: RpcClient,
    _inbox: RpcInbox,
}

fn transcript(cwd: &str, id: &str, prompt: &str, answer: &str, title: &str) -> String {
    [
        json!({"type":"user","uuid":"u1","parentUuid":null,"entrypoint":"cli","cwd":cwd,"sessionId":id,"message":{"role":"user","content":prompt}}),
        json!({"type":"assistant","uuid":"a1","parentUuid":"u1","cwd":cwd,"message":{"role":"assistant","model":"claude-haiku-4-5","content":[{"type":"text","text":answer}]}}),
        json!({"type":"ai-title","aiTitle":title,"sessionId":id}),
        json!({"type":"last-prompt","lastPrompt":prompt,"leafUuid":"a1","sessionId":id}),
    ]
    .iter()
    .map(|line| format!("{line}\n"))
    .collect()
}

fn plant(projects: &Path, project: &str, id: &str, text: &str) -> std::path::PathBuf {
    let dir = projects.join(project);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{id}.jsonl"));
    std::fs::write(&path, text).unwrap();
    path
}

impl Harness {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        // WSL home's own store and the Windows profile's store side by side.
        let local_projects = root.path().join(".claude/projects");
        plant(
            &local_projects,
            "-home-test-work",
            LOCAL_ID,
            &transcript(
                &root.path().join("work").to_string_lossy(),
                LOCAL_ID,
                "Local question",
                "Local answer",
                "Local conversation",
            ),
        );
        std::fs::create_dir_all(root.path().join("work")).unwrap();
        let foreign_root = root.path().join("windows-profile/.claude");
        let foreign_projects = foreign_root.join("projects");
        let win_cwd = r"C:\Users\Test\project";
        let main = plant(
            &foreign_projects,
            "C--Users-Test-project",
            DESKTOP_ID,
            &transcript(
                win_cwd,
                DESKTOP_ID,
                "Desktop question",
                "Desktop answer",
                "Desktop conversation",
            ),
        );
        // A subagent transcript travels with its parent.
        let sub = main.parent().unwrap().join(DESKTOP_ID).join("subagents");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("agent-1.jsonl"), "subagent record\n").unwrap();
        // An SSH session of the desktop app shares the Windows store; its
        // remote cwd stays display evidence and still lists.
        plant(
            &foreign_projects,
            "-home-remote-project",
            SSH_ID,
            &transcript(
                "/home/remote/project",
                SSH_ID,
                "SSH question",
                "SSH answer",
                "SSH conversation",
            ),
        );
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_CLAUDE_PATH", root.path().join("missing-claude"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (rpc, inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        Self {
            root,
            child,
            rpc,
            _inbox: inbox,
        }
    }
    async fn call(&self, method: &str, params: Value) -> Value {
        tokio::time::timeout(Duration::from_secs(15), self.rpc.call(method, params))
            .await
            .unwrap()
            .unwrap()
    }
    async fn initialize(&self) -> Value {
        let foreign = self.root.path().join("windows-profile/.claude");
        self.call(
            "agentd.initialize",
            json!({"nativeHistoryLocations":[{"agent":"claude","sourceId":"desktop","directory":foreign}]}),
        )
        .await
    }
    fn foreign_root(&self) -> std::path::PathBuf {
        self.root.path().join("windows-profile/.claude")
    }
    async fn stop(mut self) {
        self.call("agentd.shutdown", json!({})).await;
        self.child.wait().await.unwrap();
    }
}

fn desktop_identity() -> Value {
    json!({"agent":"claude","transport":"native","nativeSessionId":format!("desktop:{DESKTOP_ID}")})
}

#[tokio::test]
async fn host_desktop_store_lists_reads_and_copies_without_touching_the_foreign_store() {
    let h = Harness::new();
    let foreign_file = h
        .foreign_root()
        .join("projects/C--Users-Test-project")
        .join(format!("{DESKTOP_ID}.jsonl"));
    let before = std::fs::read(&foreign_file).unwrap();
    let sub_before = std::fs::read(
        foreign_file
            .parent()
            .unwrap()
            .join(DESKTOP_ID)
            .join("subagents/agent-1.jsonl"),
    )
    .unwrap();
    // Without the host location there is no desktop source at all.
    let plain = h.call("agentd.initialize", json!({})).await;
    let offer = plain["capabilities"]["nativeHistory"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["agent"] == "claude")
        .unwrap()
        .clone();
    assert!(offer.get("sources").is_none() || offer["sources"].as_array().unwrap().is_empty());
    assert!(
        h.rpc
            .call(
                "nativeHistory.list",
                json!({"agent":"claude","sourceId":"desktop"})
            )
            .await
            .is_err()
    );
    let initialized = h.initialize().await;
    let offer = initialized["capabilities"]["nativeHistory"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["agent"] == "claude")
        .unwrap()
        .clone();
    assert_eq!(offer["sources"][0]["id"], "cli");
    assert_eq!(offer["sources"][1]["id"], "desktop");
    assert_eq!(offer["sources"][1]["name"], "Claude Code desktop");
    assert_eq!(offer["sources"][1]["copyToContinue"], true);
    assert_eq!(offer["sources"][1]["resume"], false);
    assert!(offer["sources"][1].get("deletion").is_none());
    assert!(
        offer["sources"][1]["deletionUnavailableReason"]
            .as_str()
            .unwrap()
            .contains("read-only")
    );

    let listed = h
        .call(
            "nativeHistory.list",
            json!({"agent":"claude","sourceId":"desktop"}),
        )
        .await;
    assert_eq!(listed["sessions"].as_array().unwrap().len(), 2, "{listed}");
    let row = listed["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["identity"] == desktop_identity())
        .unwrap()
        .clone();
    assert_eq!(row["title"], "Desktop conversation");
    assert_eq!(row["sourceId"], "desktop");
    assert!(row.get("workspacePath").is_none());
    assert_eq!(row["sourceWorkspacePath"], r"C:\Users\Test\project");
    let ssh = listed["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["title"] == "SSH conversation")
        .unwrap()
        .clone();
    assert_eq!(ssh["workspacePath"], "/home/remote/project");

    // Search stays inside the chosen store and cursors do not cross.
    let found = h
        .call(
            "nativeHistory.list",
            json!({"agent":"claude","sourceId":"desktop","query":"Desktop answer"}),
        )
        .await;
    assert_eq!(found["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(found["sessions"][0]["identity"], desktop_identity());
    let cli = h
        .call(
            "nativeHistory.list",
            json!({"agent":"claude","sourceId":"cli"}),
        )
        .await;
    assert_eq!(cli["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(cli["sessions"][0]["title"], "Local conversation");
    assert_eq!(cli["sessions"][0]["sourceId"], "cli");

    let read = h
        .call("nativeHistory.read", json!({"identity":desktop_identity()}))
        .await;
    assert_eq!(read["historyComplete"], true);
    assert!(read.to_string().contains("Desktop answer"));
    assert_eq!(read["session"]["identity"], desktop_identity());
    // A foreign transcript is never imported or deleted in place.
    assert!(
        h.rpc
            .call(
                "nativeHistory.import",
                json!({"identity":desktop_identity()})
            )
            .await
            .is_err()
    );
    let refused = h
        .rpc
        .call(
            "nativeHistory.delete",
            json!({"identity":desktop_identity(),"nativeClientsClosed":true}),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(refused.contains("read-only"), "{refused}");
    // Without a mapped workspace the copy says so instead of guessing.
    assert!(
        h.rpc
            .call(
                "nativeHistory.continue",
                json!({"identity":desktop_identity()})
            )
            .await
            .is_err()
    );

    let workspace = h.root.path().join("work");
    let copy = h
        .call(
            "nativeHistory.continue",
            json!({"identity":desktop_identity(),"workspacePath":workspace}),
        )
        .await;
    assert_eq!(copy["copiedToContinue"], true);
    assert_eq!(copy["alreadyImported"], false);
    assert_eq!(
        copy["session"]["workspacePath"],
        workspace.to_string_lossy().as_ref()
    );
    assert_eq!(copy["session"]["nativeOrigin"], desktop_identity());
    // The copy's fresh native id names its local transcript.
    let copied_dir = h.root.path().join(".claude/projects/C--Users-Test-project");
    let mut copied_files: Vec<_> = std::fs::read_dir(&copied_dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("jsonl"))
        .collect();
    assert_eq!(copied_files.len(), 1, "{copied_dir:?}");
    let copied_path = copied_files.remove(0);
    let new_native = copied_path
        .file_stem()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert_ne!(new_native, DESKTOP_ID);
    assert!(uuid::Uuid::parse_str(&new_native).is_ok());
    // The copy's transcript (session id rewritten) and subagent live locally.
    let copied = h
        .root
        .path()
        .join(".claude/projects/C--Users-Test-project")
        .join(format!("{new_native}.jsonl"));
    let copied_text = std::fs::read_to_string(&copied).unwrap();
    assert!(copied_text.contains("Desktop answer"));
    assert!(copied_text.contains(&new_native));
    assert!(!copied_text.contains(&format!("\"sessionId\":\"{DESKTOP_ID}\"")));
    assert_eq!(
        std::fs::read_to_string(
            copied
                .parent()
                .unwrap()
                .join(&new_native)
                .join("subagents/agent-1.jsonl")
        )
        .unwrap(),
        "subagent record\n"
    );
    assert_eq!(std::fs::read(&foreign_file).unwrap(), before);
    assert_eq!(
        std::fs::read(
            foreign_file
                .parent()
                .unwrap()
                .join(DESKTOP_ID)
                .join("subagents/agent-1.jsonl")
        )
        .unwrap(),
        sub_before
    );
    let duplicate = h
        .call(
            "nativeHistory.continue",
            json!({"identity":desktop_identity(),"workspacePath":workspace}),
        )
        .await;
    assert_eq!(duplicate["alreadyImported"], true);
    assert_eq!(
        duplicate["session"]["sessionId"],
        copy["session"]["sessionId"]
    );
    let again = h
        .call(
            "nativeHistory.list",
            json!({"agent":"claude","sourceId":"desktop"}),
        )
        .await;
    let marked = again["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["identity"] == desktop_identity())
        .unwrap();
    assert_eq!(marked["importedSessionId"], copy["session"]["sessionId"]);
    // Claude's desktop app wrote to the original after the copy:
    // continuing says so, and copies again when asked.
    std::fs::File::options()
        .write(true)
        .open(&foreign_file)
        .unwrap()
        .set_modified(std::time::SystemTime::now() + Duration::from_secs(120))
        .unwrap();
    let stale = h
        .call(
            "nativeHistory.continue",
            json!({"identity":desktop_identity(),"workspacePath":workspace}),
        )
        .await;
    assert_eq!(stale["session"]["sessionId"], copy["session"]["sessionId"]);
    assert_eq!(stale["sourceNewer"], true);
    let fresh = h
        .call(
            "nativeHistory.continue",
            json!({"identity":desktop_identity(),"workspacePath":workspace,"copyAgain":true}),
        )
        .await;
    assert_eq!(fresh["alreadyImported"], false);
    assert_ne!(fresh["session"]["sessionId"], copy["session"]["sessionId"]);
    let current = h
        .call(
            "nativeHistory.continue",
            json!({"identity":desktop_identity(),"workspacePath":workspace}),
        )
        .await;
    assert_eq!(
        current["session"]["sessionId"],
        fresh["session"]["sessionId"]
    );
    assert!(current.get("sourceNewer").is_none(), "{current}");
    h.stop().await;
}

/// The model and effort chosen for a copy are the copy's own, kept in its
/// record so its first turn runs on them (a copy asked for haiku
/// at low ran on the copied conversation's sonnet instead).
#[tokio::test]
async fn desktop_copy_keeps_the_model_and_effort_chosen_for_it() {
    let h = Harness::new();
    h.initialize().await;
    let workspace = h.root.path().join("work");
    let copy = h
        .call(
            "nativeHistory.continue",
            json!({"identity":desktop_identity(),"workspacePath":workspace,"model":"haiku","reasoningEffort":"low"}),
        )
        .await;
    assert_eq!(copy["copiedToContinue"], true);
    let session_id = copy["session"]["sessionId"].clone();
    let opened = h
        .call(
            "session.open",
            json!({"sessionId":session_id,"deferStart":true}),
        )
        .await;
    let options = opened["snapshot"]["configOptions"].as_array().unwrap();
    let value = |id: &str| {
        options
            .iter()
            .find(|option| option["id"] == id)
            .map(|option| option["currentValue"].clone())
    };
    assert_eq!(value("model"), Some(json!("haiku")), "{opened}");
    assert_eq!(value("reasoning_effort"), Some(json!("low")), "{opened}");
    h.stop().await;
}

#[tokio::test]
async fn absent_desktop_store_never_falls_back_and_duplicate_locations_are_refused() {
    let h = Harness::new();
    h.initialize().await;
    // A configured but absent store lists nothing instead of WSL's own.
    h.call(
        "agentd.initialize",
        json!({"nativeHistoryLocations":[{"agent":"claude","sourceId":"desktop","directory":h.root.path().join("absent-windows-store")}]}),
    )
    .await;
    let empty = h
        .call(
            "nativeHistory.list",
            json!({"agent":"claude","sourceId":"desktop"}),
        )
        .await;
    assert!(empty["sessions"].as_array().unwrap().is_empty(), "{empty}");
    assert!(
        h.rpc
            .call("nativeHistory.read", json!({"identity":desktop_identity()}))
            .await
            .is_err()
    );
    // Two stores for one Agent are refused whole; the live one keeps working.
    let entry = json!({"agent":"claude","sourceId":"desktop","directory":h.foreign_root()});
    assert!(
        h.rpc
            .call(
                "agentd.initialize",
                json!({"nativeHistoryLocations":[entry.clone(), entry]})
            )
            .await
            .is_err()
    );
    h.stop().await;
}

#[tokio::test]
async fn desktop_copy_survives_a_service_restart_without_rewriting_the_foreign_store() {
    let root = tempfile::tempdir().unwrap();
    // Reuse the harness layout by hand so the same directories restart.
    let foreign_root = root.path().join("windows-profile/.claude");
    let foreign_projects = foreign_root.join("projects");
    let main = plant(
        &foreign_projects,
        "C--Users-Test-project",
        DESKTOP_ID,
        &transcript(
            r"C:\Users\Test\project",
            DESKTOP_ID,
            "Desktop question",
            "Desktop answer",
            "Desktop conversation",
        ),
    );
    let before = std::fs::read(&main).unwrap();
    std::fs::create_dir_all(root.path().join(".claude/projects")).unwrap();
    std::fs::create_dir_all(root.path().join("work")).unwrap();
    let start = |root: &Path| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root)
            .env("SYNCHORD_STATE_DIR", root.join("state"))
            .env("SYNCHORD_CLAUDE_PATH", root.join("missing-claude"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (rpc, inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        (child, rpc, inbox)
    };
    let (mut child, rpc, _inbox) = start(root.path());
    let call = |method: &'static str, params: Value| {
        let rpc = rpc.clone();
        async move {
            tokio::time::timeout(Duration::from_secs(15), rpc.call(method, params))
                .await
                .unwrap()
                .unwrap()
        }
    };
    call(
        "agentd.initialize",
        json!({"nativeHistoryLocations":[{"agent":"claude","sourceId":"desktop","directory":foreign_root}]}),
    )
    .await;
    let workspace = root.path().join("work");
    let copy = call(
        "nativeHistory.continue",
        json!({"identity":desktop_identity(),"workspacePath":workspace}),
    )
    .await;
    let session_id = copy["session"]["sessionId"].clone();
    call("agentd.shutdown", json!({})).await;
    child.wait().await.unwrap();
    let (mut child2, rpc2, _inbox2) = start(root.path());
    let call2 = |method: &'static str, params: Value| {
        let rpc = rpc2.clone();
        async move {
            tokio::time::timeout(Duration::from_secs(15), rpc.call(method, params))
                .await
                .unwrap()
                .unwrap()
        }
    };
    call2(
        "agentd.initialize",
        json!({"nativeHistoryLocations":[{"agent":"claude","sourceId":"desktop","directory":foreign_root}]}),
    )
    .await;
    let read = call2("nativeHistory.read", json!({"identity":desktop_identity()})).await;
    assert_eq!(read["session"]["title"], "Desktop conversation");
    assert_eq!(read["session"]["importedSessionId"], session_id);
    assert_eq!(std::fs::read(&main).unwrap(), before);
    call2("agentd.shutdown", json!({})).await;
    child2.wait().await.unwrap();
}
