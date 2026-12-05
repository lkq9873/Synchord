//! Conversations without a cap, through production dispatch: opened
//! from their record without their Agent, started when used, and giving up
//! their Agent process after sitting idle out of view. Stand-in Agents
//! (`fixtures/codex-launcher.py` in front of `fixtures/codex-subagents.py`,
//! and `fixtures/turn-handoff.py`); no credentials, network or model.
#![cfg(target_os = "linux")]
use serde_json::{Value, json};
use std::{
    os::unix::fs::PermissionsExt,
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use synchord_protocol::{RpcClient, RpcInbound, RpcTransportError, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};

enum Codex {
    /// The npm-launcher stand-in, whose app-server is the subagents
    /// simulator: its thread resumes, and its processes can be counted.
    Launcher,
    /// `turn-handoff.py`: a turn ends only when `$HOME/go` appears, and no
    /// thread resumes.
    Handoff,
}

struct Harness {
    root: tempfile::TempDir,
    rpc: RpcClient,
    agentd: Child,
    released: Arc<Mutex<Vec<String>>>,
}

impl Harness {
    async fn start(codex: Codex, idle_release_ms: Option<u64>) -> Self {
        let root = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| {
            let path = root.path().join(name);
            std::fs::write(&path, text).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        match codex {
            Codex::Launcher => {
                write("codex", include_str!("fixtures/codex-launcher.py"));
                write(
                    "codex-subagents.py",
                    include_str!("fixtures/codex-subagents.py"),
                );
                write(
                    "codex-native",
                    &format!(
                        "#!/bin/sh\nexec /usr/bin/python3 '{}' \"$@\"\n",
                        root.path().join("codex-subagents.py").display()
                    ),
                );
            }
            Codex::Handoff => write("codex", include_str!("fixtures/turn-handoff.py")),
        }
        std::fs::create_dir(root.path().join("workspace")).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
        command
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_CODEX_PATH", root.path().join("codex"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true);
        if let Some(ms) = idle_release_ms {
            command.env("SYNCHORD_IDLE_RELEASE_MS", ms.to_string());
        }
        let mut agentd = command.spawn().unwrap();
        let (rpc, mut inbox) =
            connect_rpc(agentd.stdout.take().unwrap(), agentd.stdin.take().unwrap());
        let released = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&released);
        tokio::spawn(async move {
            while let Some(message) = inbox.recv().await {
                if let RpcInbound::Notification(notification) = message
                    && notification.method == "session.released"
                {
                    seen.lock().unwrap().push(
                        notification.params["sessionId"]
                            .as_str()
                            .unwrap()
                            .to_owned(),
                    );
                }
            }
        });
        Self {
            root,
            rpc,
            agentd,
            released,
        }
    }

    async fn try_call(&self, method: &str, params: Value) -> Result<Value, RpcTransportError> {
        timeout(Duration::from_secs(30), self.rpc.call(method, params))
            .await
            .unwrap_or_else(|_| panic!("{method} timed out"))
    }

    async fn call(&self, method: &str, params: Value) -> Value {
        self.try_call(method, params)
            .await
            .unwrap_or_else(|error| panic!("{method}: {error}"))
    }

    async fn create(&self) -> String {
        let created = self
            .call(
                "session.create",
                json!({
                    "agent": "codex",
                    "workspacePath": self.root.path().join("workspace"),
                    "transport": "native"
                }),
            )
            .await;
        created["snapshot"]["sessionId"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    async fn focus(&self, session: Option<&str>) {
        self.call("session.focus", json!({"sessionId": session}))
            .await;
    }

    fn released(&self) -> Vec<String> {
        self.released.lock().unwrap().clone()
    }

    async fn wait_released(&self, session: &str, within: Duration) -> bool {
        let deadline = Instant::now() + within;
        while Instant::now() < deadline {
            if self.released().iter().any(|id| id == session) {
                return true;
            }
            sleep(Duration::from_millis(20)).await;
        }
        false
    }

    async fn events(&self, session: &str) -> Vec<Value> {
        self.call(
            "session.events",
            json!({"sessionId": session, "afterSeq": 0}),
        )
        .await["events"]
            .as_array()
            .unwrap()
            .clone()
    }

    async fn wait_turn_completed(&self, session: &str) {
        timeout(Duration::from_secs(10), async {
            loop {
                if self
                    .events(session)
                    .await
                    .iter()
                    .any(|event| event["event"]["type"] == "turn_completed")
                {
                    return;
                }
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the turn completed");
    }

    /// The launcher's app-servers still running.
    fn running_natives(&self) -> Vec<u32> {
        std::fs::read_to_string(self.root.path().join("native.pids"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| line.trim().parse().ok())
            .filter(|pid| running(*pid))
            .collect()
    }

    async fn stop(mut self) {
        let _ = timeout(
            Duration::from_secs(5),
            self.rpc.call("agentd.shutdown", json!({})),
        )
        .await;
        let _ = timeout(Duration::from_secs(5), self.agentd.wait()).await;
    }
}

/// Whether `pid` still runs; a zombie waits only to be reaped.
fn running(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
        stat.rsplit_once(')')
            .and_then(|(_, rest)| rest.split_whitespace().next())
            .is_some_and(|state| !matches!(state, "Z" | "X"))
    })
}

async fn eventually(within: Duration, mut check: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + within;
    while Instant::now() < deadline {
        if check() {
            return true;
        }
        sleep(Duration::from_millis(20)).await;
    }
    check()
}

/// Opening shows the conversation from its record and starts nothing; an
/// open without `deferStart` starts its Agent on the same native thread.
#[tokio::test]
async fn opening_reads_the_record_and_starts_no_agent() {
    let harness = Harness::start(Codex::Launcher, None).await;
    let session = harness.create().await;
    harness
        .call(
            "turn.start",
            json!({"sessionId": session, "prompt": "Count the files with a helper"}),
        )
        .await;
    harness.wait_turn_completed(&session).await;
    harness
        .call("session.close", json!({"sessionId": session}))
        .await;
    assert!(harness.running_natives().is_empty());

    let opened = harness
        .call(
            "session.open",
            json!({"sessionId": session, "deferStart": true}),
        )
        .await;
    assert_eq!(opened["dormant"], true, "{opened:#}");
    assert!(opened.get("unavailableReason").is_none());
    assert_eq!(opened["snapshot"]["turns"].as_array().unwrap().len(), 1);
    assert_eq!(opened["snapshot"]["runtime"], "ready");
    sleep(Duration::from_millis(300)).await;
    assert!(
        harness.running_natives().is_empty(),
        "opening started {:?}",
        harness.running_natives()
    );
    // Its terminal opens where its Agent would work.
    let terminal = harness
        .call(
            "terminal.open",
            json!({"owner": {"type": "session", "session_id": session}, "cols": 80, "rows": 24, "profile": "sh"}),
        )
        .await;
    harness
        .call(
            "terminal.close",
            json!({"terminalId": terminal["terminalId"]}),
        )
        .await;

    let started = harness
        .call("session.open", json!({"sessionId": session}))
        .await;
    assert!(started.get("dormant").is_none(), "{started:#}");
    assert_eq!(started["nativeResumed"], true);
    assert_eq!(harness.running_natives().len(), 1);
    // Opened again while live, it answers as live.
    let again = harness
        .call(
            "session.open",
            json!({"sessionId": session, "deferStart": true}),
        )
        .await;
    assert!(again.get("dormant").is_none(), "{again:#}");
    harness.stop().await;
}

/// Idle and out of view past the release time, a conversation gives up its
/// Agent process and says so; used again, it resumes the same thread.
#[tokio::test]
async fn an_idle_conversation_out_of_view_gives_up_its_process_and_comes_back() {
    let harness = Harness::start(Codex::Launcher, Some(300)).await;
    let session = harness.create().await;
    assert_eq!(harness.running_natives().len(), 1);
    assert!(
        harness
            .wait_released(&session, Duration::from_secs(10))
            .await
    );
    assert!(
        eventually(Duration::from_secs(5), || harness
            .running_natives()
            .is_empty())
        .await,
        "still running: {:?}",
        harness.running_natives()
    );
    let reopened = harness
        .call("session.open", json!({"sessionId": session}))
        .await;
    assert_eq!(reopened["nativeResumed"], true);
    assert_eq!(harness.running_natives().len(), 1);
    // And it can be closed as ever.
    let closed = harness
        .call("session.close", json!({"sessionId": session}))
        .await;
    assert_eq!(closed["closed"], true);
    harness.stop().await;
}

/// The conversation in view keeps its process however long it idles; out of
/// view, it goes like any other.
#[tokio::test]
async fn the_conversation_in_view_keeps_its_process() {
    let harness = Harness::start(Codex::Launcher, Some(200)).await;
    let shown = harness.create().await;
    harness.focus(Some(&shown)).await;
    let other = harness.create().await;
    assert!(harness.wait_released(&other, Duration::from_secs(10)).await);
    sleep(Duration::from_millis(800)).await;
    assert!(
        !harness.released().contains(&shown),
        "{:?}",
        harness.released()
    );
    assert_eq!(harness.running_natives().len(), 1);
    harness.focus(None).await;
    assert!(harness.wait_released(&shown, Duration::from_secs(10)).await);
    harness.stop().await;
}

/// A running turn keeps its conversation's process, out of view or not, and
/// the release waits for the idle time after it ends.
#[tokio::test]
async fn a_running_turn_keeps_its_process_until_it_ends() {
    let harness = Harness::start(Codex::Handoff, Some(200)).await;
    let session = harness.create().await;
    harness
        .call(
            "turn.start",
            json!({"sessionId": session, "prompt": "hold"}),
        )
        .await;
    sleep(Duration::from_millis(1200)).await;
    assert!(harness.released().is_empty(), "{:?}", harness.released());
    std::fs::write(harness.root.path().join("go"), "").unwrap();
    harness.wait_turn_completed(&session).await;
    assert!(
        harness
            .wait_released(&session, Duration::from_secs(10))
            .await
    );
    harness.stop().await;
}

/// A conversation that never had a turn starts afresh when its Agent cannot
/// resume it: there is nothing to lose. One with turns still asks.
#[tokio::test]
async fn only_a_conversation_without_turns_starts_afresh_without_asking() {
    let harness = Harness::start(Codex::Handoff, None).await;
    let empty = harness.create().await;
    harness
        .call("session.close", json!({"sessionId": empty}))
        .await;
    // The stand-in's thread does not resume; the open still succeeds, on a
    // fresh thread (which the stand-in names as it named the first).
    let reopened = harness
        .try_call("session.open", json!({"sessionId": empty}))
        .await;
    assert!(reopened.is_ok(), "{reopened:?}");

    let used = harness.create().await;
    harness
        .call("turn.start", json!({"sessionId": used, "prompt": "hold"}))
        .await;
    std::fs::write(harness.root.path().join("go"), "").unwrap();
    harness.wait_turn_completed(&used).await;
    harness
        .call("session.close", json!({"sessionId": used}))
        .await;
    match harness
        .try_call("session.open", json!({"sessionId": used}))
        .await
    {
        Err(RpcTransportError::Remote { code, .. }) => assert_eq!(code, -32005),
        other => panic!("a conversation with turns was replaced without asking: {other:?}"),
    }
    harness.stop().await;
}

/// More conversations than the retired cap's highest setting (eight) run at
/// once.
#[tokio::test]
async fn there_is_no_cap_on_conversations() {
    let harness = Harness::start(Codex::Handoff, None).await;
    let mut sessions = Vec::new();
    for _ in 0..10 {
        sessions.push(harness.create().await);
    }
    let state = harness.call("state.snapshot", json!({})).await;
    assert_eq!(state["sessions"].as_array().unwrap().len(), 10);
    assert!(state["settings"].get("maxLiveSessions").is_none());
    let initialized = harness.call("agentd.initialize", json!({})).await;
    assert!(initialized.get("liveAgentSessionLimit").is_none());
    harness.stop().await;
}

/// A phone watching an idle conversation must not acquire it, focus it or
/// keep its native process alive. After release, reads must not resume it.
#[tokio::test]
async fn passive_phone_reads_do_not_prevent_idle_release_or_resume_the_agent() {
    let harness = Harness::start(Codex::Launcher, Some(300)).await;
    let session = harness.create().await;
    let mut saw_live = false;
    for _ in 0..20 {
        let view = harness
            .call("session.inspect", json!({"sessionId":session}))
            .await;
        saw_live |= view["session"]["live"] == true;
        let catalog = harness.call("session.list", json!({})).await;
        assert_eq!(catalog["sessions"][0]["sessionId"], session);
        if !harness.released().is_empty() {
            break;
        }
        sleep(Duration::from_millis(100)).await;
    }
    assert!(saw_live);
    assert!(
        harness
            .wait_released(&session, Duration::from_secs(3))
            .await
    );
    for _ in 0..3 {
        let view = harness
            .call("session.inspect", json!({"sessionId":session}))
            .await;
        assert_eq!(view["session"]["live"], false);
        harness.call("session.list", json!({})).await;
    }
    assert!(harness.running_natives().is_empty());
    harness.stop().await;
}
