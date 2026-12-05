//! Muse's full access -- `muse --yolo` -- through production dispatch: a host's
//! sandbox follows its conversation's mode, and a switch across it restarts the
//! host on the same native session. Owned stand-in peer; no model.
#![cfg(unix)]
use base64::Engine as _;
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};

/// `muse serve`'s flags for `muse --yolo`'s posture; approval is on the wire.
const SANDBOX_OFF: [&str; 2] = ["--disable-sandbox", "--trust-workspace"];

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    rpc: RpcClient,
}
impl Harness {
    async fn new(environment: &[(&str, &str)]) -> Self {
        let root = tempfile::tempdir().unwrap();
        let muse = root.path().join("muse");
        std::fs::write(&muse, include_str!("fixtures/session-fork.py")).unwrap();
        std::fs::set_permissions(&muse, std::fs::Permissions::from_mode(0o755)).unwrap();
        Self::start(root, environment)
    }
    /// A service on what `root` keeps.
    fn start(root: tempfile::TempDir, environment: &[(&str, &str)]) -> Self {
        let muse = root.path().join("muse");
        let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
        command
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_MUSE_PATH", &muse);
        for (name, value) in environment {
            command.env(name, value);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (rpc, mut inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        tokio::spawn(async move { while inbox.recv().await.is_some() {} });
        Self { root, child, rpc }
    }
    async fn try_call(&self, method: &str, params: Value) -> Result<Value, String> {
        timeout(Duration::from_secs(20), self.rpc.call(method, params))
            .await
            .unwrap()
            .map_err(|error| error.to_string())
    }
    async fn call(&self, method: &str, params: Value) -> Value {
        self.try_call(method, params).await.unwrap()
    }
    async fn create(&self, mode: Option<&str>) -> Value {
        let mut params = json!({"agent":"muse","workspacePath":self.root.path(),"transport":"msp"});
        if let Some(mode) = mode {
            params["permissionMode"] = json!(mode);
        }
        self.call("session.create", params).await["snapshot"]["sessionId"].clone()
    }
    async fn set_mode(&self, session: &Value, mode: &str) -> Result<Value, String> {
        self.try_call(
            "session.setConfigOption",
            json!({"sessionId":session,"configId":"permission_mode","value":mode}),
        )
        .await
        .map(|changed| shown(&changed["configOptions"]))
    }
    async fn mode(&self, session: &Value) -> Value {
        let snapshot = self
            .call("session.snapshot", json!({"sessionId":session}))
            .await;
        shown(&snapshot["configOptions"])
    }
    /// Start a turn and wait until the conversation is idle again.
    async fn turn(&self, session: &Value, prompt: &str) {
        self.call("turn.start", json!({"sessionId":session,"prompt":prompt}))
            .await;
        timeout(Duration::from_secs(5), async {
            loop {
                let snapshot = self
                    .call("session.snapshot", json!({"sessionId":session}))
                    .await;
                if snapshot["runtime"] == "ready" {
                    break;
                }
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }
    fn log(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
    /// Each `muse serve` host started, in order: its pid and sandbox flags.
    fn hosts(&self) -> Vec<(u64, Vec<String>)> {
        self.log()
            .into_iter()
            .filter(|call| {
                call["argv"]
                    .as_array()
                    .is_some_and(|argv| argv.contains(&json!("serve")))
            })
            .map(|call| {
                let flags = call["argv"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|arg| SANDBOX_OFF.contains(arg))
                    .map(str::to_owned)
                    .collect();
                (call["pid"].as_u64().unwrap(), flags)
            })
            .collect()
    }
    /// The process that answered each call of `method`, with its parameters.
    fn calls(&self, method: &str) -> Vec<(u64, Value)> {
        self.log()
            .into_iter()
            .filter(|call| call["request"]["method"] == method)
            .map(|call| {
                (
                    call["pid"].as_u64().unwrap(),
                    call["request"]["params"].clone(),
                )
            })
            .collect()
    }
    /// Stopped; what it kept is in the folder given back.
    async fn stop(mut self) -> tempfile::TempDir {
        self.call("agentd.shutdown", json!({})).await;
        timeout(Duration::from_secs(5), self.child.wait())
            .await
            .unwrap()
            .unwrap();
        self.root
    }
}

fn shown(options: &Value) -> Value {
    options
        .as_array()
        .unwrap()
        .iter()
        .find(|option| option["id"] == "permission_mode")
        .unwrap()["currentValue"]
        .clone()
}

fn running(pid: u64) -> bool {
    std::path::Path::new(&format!("/proc/{pid}")).exists()
}

#[tokio::test]
async fn a_new_conversation_runs_as_muse_yolo_and_the_sandbox_switch_restarts_its_host() {
    let h = Harness::new(&[]).await;
    let session = h.create(None).await;
    assert_eq!(h.mode(&session).await, "full-access");
    assert_eq!(h.hosts().len(), 1);
    assert_eq!(h.hosts()[0].1, SANDBOX_OFF);
    h.turn(&session, "first").await;

    // Into the sandbox: a new host resumes the same native session, once the
    // first has exited and released it.
    assert_eq!(h.set_mode(&session, "allowAll").await.unwrap(), "allowAll");
    let hosts = h.hosts();
    assert_eq!(hosts.len(), 2);
    assert!(hosts[1].1.is_empty(), "{hosts:?}");
    assert!(!running(hosts[0].0), "the first host still runs");
    let resumed = h.calls("session/resume");
    assert_eq!(resumed.len(), 1);
    assert_eq!(resumed[0].0, hosts[1].0);
    assert_eq!(resumed[0].1["sessionId"], "source-session");
    assert_eq!(h.mode(&session).await, "allowAll");

    // A change inside the sandbox stays live on the same host.
    assert_eq!(
        h.set_mode(&session, "onRequest").await.unwrap(),
        "onRequest"
    );
    assert_eq!(h.hosts().len(), 2);
    let set = h.calls("session/setApprovalMode");
    assert_eq!(set.last().unwrap().0, hosts[1].0);
    assert_eq!(set.last().unwrap().1["mode"], "onRequest");

    // Out of it again, as `/yolo` asks.
    assert_eq!(
        h.set_mode(&session, "full-access").await.unwrap(),
        "full-access"
    );
    let hosts = h.hosts();
    assert_eq!(hosts.len(), 3);
    assert_eq!(hosts[2].1, SANDBOX_OFF);
    assert_eq!(h.calls("session/resume").len(), 2);

    // The conversation kept its history across both restarts and still runs.
    h.turn(&session, "second").await;
    let events = h
        .call("session.events", json!({"sessionId":session,"afterSeq":0}))
        .await;
    let prompts: Vec<Value> = events["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["event"]["type"] == "turn_started")
        .map(|event| event["event"]["prompt"].clone())
        .collect();
    assert_eq!(prompts, [json!("first"), json!("second")]);
    h.stop().await;
}

/// Muse Code reads a workspace's own skills only where it trusts the
/// workspace, and a full access conversation's host is started trusting its
/// own: the page's listing and the conversation's `/skills` ask as that
/// conversation does, and for no conversation as a new one would.
#[tokio::test]
async fn a_workspace_s_own_skills_are_asked_for_as_its_conversation_trusts_it() {
    let h = Harness::new(&[]).await;
    // Whether each `muse skills list` so far trusted the workspace.
    let trusted = |h: &Harness| -> Vec<bool> {
        h.log()
            .iter()
            .filter_map(|call| call["argv"].as_array())
            .filter(|argv| argv.first() == Some(&json!("skills")) && argv.contains(&json!("list")))
            .map(|argv| argv.contains(&json!("--trust-workspace")))
            .collect()
    };
    let page = |session: Option<&Value>| {
        let mut params = json!({"agent": "muse", "workspacePath": h.root.path()});
        if let Some(session) = session {
            params["sessionId"] = session.clone();
        }
        h.call("agent.extensions", params)
    };
    page(None).await;
    assert_eq!(trusted(&h), [true]);
    let session = h.create(None).await;
    page(Some(&session)).await;
    h.turn(&session, "/skills").await;
    assert_eq!(trusted(&h), [true, true, true]);
    // In the sandbox the host was not told to trust it: Muse Code's own answer.
    h.set_mode(&session, "allowAll").await.unwrap();
    page(Some(&session)).await;
    h.turn(&session, "/skills").await;
    assert_eq!(trusted(&h), [true, true, true, false, false]);
    h.stop().await;
}

/// A conversation keeps its own posture when it is opened again: a sandboxed
/// one is not widened by the new default, and full access stays full access.
#[tokio::test]
async fn each_conversation_reopens_in_the_sandbox_posture_it_had() {
    for (mode, flags) in [("allowAll", &[][..]), ("full-access", &SANDBOX_OFF[..])] {
        let h = Harness::new(&[]).await;
        let session = h.create(Some(mode)).await;
        h.call("session.close", json!({"sessionId":session})).await;
        h.call(
            "session.open",
            json!({"sessionId":session,"allowReplacement":false}),
        )
        .await;
        assert_eq!(h.mode(&session).await, mode);
        let hosts = h.hosts();
        assert_eq!(hosts.len(), 2);
        assert!(hosts.iter().all(|(_, used)| used == flags), "{hosts:?}");
        h.stop().await;
    }
}

#[tokio::test]
async fn the_sandbox_does_not_switch_during_a_turn() {
    let h = Harness::new(&[("HOLD_TURN", "1")]).await;
    let session = h.create(None).await;
    h.call("turn.start", json!({"sessionId":session,"prompt":"hold"}))
        .await;
    let refused = h.set_mode(&session, "allowAll").await.unwrap_err();
    assert!(refused.contains("wait for the current turn"), "{refused}");
    assert_eq!(h.hosts().len(), 1);
    assert_eq!(h.mode(&session).await, "full-access");
    h.stop().await;
}

/// A conversation started without commands or file writes before they went is given Muse's own two flags when it is opened again, and
/// nothing else is changed for it: full access stays full access, on the
/// permission profile it has.
#[tokio::test]
async fn an_earlier_conversation_without_commands_or_writes_keeps_only_muses_own_flags() {
    let h = Harness::new(&[]).await;
    let session = h.create(None).await;
    h.turn(&session, "first").await;
    let root = h.stop().await;
    let folder = root.path().join("state").join("session-tool-restrictions");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join(format!(
            "{}.json",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(session.as_str().unwrap())
        )),
        r#"{"agent":"muse","restrictions":{"disableWrite":true,"disableShell":true}}"#,
    )
    .unwrap();

    let h = Harness::start(root, &[]);
    h.call("session.open", json!({"sessionId": session})).await;
    assert_eq!(h.mode(&session).await, "full-access");
    let hosts: Vec<Vec<Value>> = h
        .log()
        .iter()
        .filter_map(|call| call["argv"].as_array().cloned())
        .filter(|argv| argv.contains(&json!("serve")))
        .collect();
    assert_eq!(hosts.len(), 2, "{hosts:?}");
    for flag in ["--disable-write", "--disable-shell"] {
        assert!(!hosts[0].contains(&json!(flag)), "{hosts:?}");
        assert!(hosts[1].contains(&json!(flag)), "{hosts:?}");
    }
    for flag in SANDBOX_OFF {
        assert!(hosts[1].contains(&json!(flag)), "{hosts:?}");
    }
    assert!(h.calls("session/setPermissionProfile").is_empty());
    let resumed = h.calls("session/resume");
    assert_eq!(resumed.len(), 1);
    assert!(resumed[0].1.get("permissionProfile").is_none());
    h.stop().await;
}
