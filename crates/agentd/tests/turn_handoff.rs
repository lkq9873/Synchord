//! A turn started the moment the last one is seen ending is accepted by every
//! Agent's adapter, the way the desktop's queue drain starts one: the ended
//! turn's slot is free by then, or the start waits while it is freed. It is
//! never refused as a turn still running.
//!
//! Owned peers run no model and end each turn only when told, and agentd's
//! notification of that end is longer than a pipe holds. Holding back agentd's
//! output from the turn's final timing, which agentd writes just before the
//! end, keeps agentd inside that notification, with its snapshot already
//! `ready`, for as long as the test needs.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{
    os::unix::fs::PermissionsExt,
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, DuplexStream},
    process::{Child, ChildStdout, Command},
    sync::{Semaphore, mpsc},
    time::{sleep, timeout},
};

const HANDOFFS: usize = 3;
/// A turn's measured duration, which agentd writes just before the turn's end.
const TURN_ENDING: &[u8] = br#""elapsed_ms":"#;

/// agentd's output on its way to the client, which can be held back from the
/// moment a turn starts ending.
struct Hold {
    armed: Arc<AtomicBool>,
    held: mpsc::UnboundedReceiver<()>,
    release: Arc<Semaphore>,
}

fn relay(mut from: ChildStdout) -> (DuplexStream, Hold) {
    let (output, mut to) = tokio::io::duplex(64 * 1024);
    let armed = Arc::new(AtomicBool::new(false));
    let release = Arc::new(Semaphore::new(0));
    let (announce, held) = mpsc::unbounded_channel();
    let hold = Hold {
        armed: armed.clone(),
        held,
        release: release.clone(),
    };
    tokio::spawn(async move {
        let mut buffer = vec![0; 8 * 1024];
        let mut recent = Vec::new();
        loop {
            let read = match from.read(&mut buffer).await {
                Ok(0) | Err(_) => break,
                Ok(read) => read,
            };
            if to.write_all(&buffer[..read]).await.is_err() {
                break;
            }
            recent.extend_from_slice(&buffer[..read]);
            let seen = recent
                .windows(TURN_ENDING.len())
                .any(|window| window == TURN_ENDING);
            // Enough of the end of this read to find a marker split across two.
            recent.drain(..recent.len().saturating_sub(TURN_ENDING.len() - 1));
            if seen && armed.swap(false, Ordering::SeqCst) {
                let _ = announce.send(());
                let Ok(permit) = release.acquire().await else {
                    break;
                };
                permit.forget();
            }
        }
    });
    (output, hold)
}

async fn call(rpc: &RpcClient, method: &str, params: Value) -> Result<Value, String> {
    timeout(Duration::from_secs(20), rpc.call(method, params))
        .await
        .unwrap_or_else(|_| panic!("agentd did not answer {method}"))
        .map_err(|error| error.to_string())
}

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    rpc: RpcClient,
    hold: Hold,
    session: Value,
}

impl Harness {
    async fn new(agent: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
        command
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("SYNCHORD_STATE_DIR", root.path().join("state"));
        for (kind, filename) in [
            ("CODEX", "codex"),
            ("CLAUDE", "claude"),
            ("GROK", "grok"),
            ("MUSE", "muse"),
        ] {
            let path = root.path().join(filename);
            std::fs::write(&path, include_str!("fixtures/turn-handoff.py")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            command.env(format!("SYNCHORD_{kind}_PATH"), path);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (output, hold) = relay(child.stdout.take().unwrap());
        let (rpc, mut inbox) = connect_rpc(output, child.stdin.take().unwrap());
        tokio::spawn(async move { while inbox.recv().await.is_some() {} });
        let transport = match agent {
            "grok" => "acp",
            "muse" => "msp",
            _ => "native",
        };
        let created = call(
            &rpc,
            "session.create",
            json!({"agent":agent,"workspacePath":root.path(),"transport":transport}),
        )
        .await
        .unwrap_or_else(|error| panic!("{agent} did not open: {error}"));
        Self {
            session: created["snapshot"]["sessionId"].clone(),
            root,
            child,
            rpc,
            hold,
        }
    }

    fn start(&self, prompt: &str) -> tokio::task::JoinHandle<Result<Value, String>> {
        let (rpc, params) = (
            self.rpc.clone(),
            json!({"sessionId":self.session,"prompt":prompt}),
        );
        tokio::spawn(async move { call(&rpc, "turn.start", params).await })
    }

    /// Tell the peer to end the turn it is running.
    fn end_turn(&self) {
        std::fs::write(self.root.path().join("go"), "").unwrap();
    }

    async fn wait_ready(&self) {
        timeout(Duration::from_secs(10), async {
            while call(
                &self.rpc,
                "session.snapshot",
                json!({"sessionId":self.session}),
            )
            .await
            .unwrap()["runtime"]
                != "ready"
            {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the last turn did not end");
    }

    /// The journal's turn starts and ends, in order.
    async fn turn_boundaries(&self) -> Vec<String> {
        let (mut boundaries, mut after) = (Vec::new(), 0);
        loop {
            let page = call(
                &self.rpc,
                "session.events",
                json!({"sessionId":self.session,"afterSeq":after}),
            )
            .await
            .unwrap();
            for event in page["events"].as_array().unwrap() {
                after = event["seq"].as_u64().unwrap();
                let kind = event["event"]["type"].as_str().unwrap();
                if kind == "turn_started" || kind == "turn_completed" {
                    boundaries.push(kind.to_owned());
                }
            }
            if page["hasMore"] != true {
                return boundaries;
            }
        }
    }

    async fn stop(mut self) {
        call(&self.rpc, "agentd.shutdown", json!({})).await.unwrap();
        timeout(Duration::from_secs(5), self.child.wait())
            .await
            .unwrap()
            .unwrap();
    }
}

async fn hand_off(agent: &str) {
    let mut h = Harness::new(agent).await;
    h.start("turn 0")
        .await
        .unwrap()
        .unwrap_or_else(|error| panic!("{agent} did not start its first turn: {error}"));
    for turn in 1..=HANDOFFS {
        h.hold.armed.store(true, Ordering::SeqCst);
        h.end_turn();
        timeout(Duration::from_secs(10), h.hold.held.recv())
            .await
            .unwrap_or_else(|_| panic!("{agent}'s turn {} did not end", turn - 1))
            .unwrap();
        // agentd is ending that turn: its snapshot reads `ready` as it writes
        // the end, which the pipe cannot take whole.
        let next = h.start(&format!("turn {turn}"));
        // Time for agentd to take the start to the adapter while it waits.
        sleep(Duration::from_millis(300)).await;
        h.hold.release.add_permits(1);
        let started = timeout(Duration::from_secs(20), next)
            .await
            .unwrap_or_else(|_| panic!("{agent} never answered the start of turn {turn}"))
            .unwrap();
        assert!(
            started.is_ok(),
            "{agent} refused turn {turn}, started as turn {} ended: {started:?}",
            turn - 1
        );
    }
    h.end_turn();
    h.wait_ready().await;
    // Every turn began after the one before it ended. The snapshot reads
    // ready as the last end is applied, a moment before it is journaled, so
    // the journal is read until that end is in it.
    let expected = ["turn_started", "turn_completed"].repeat(HANDOFFS + 1);
    let boundaries = timeout(Duration::from_secs(10), async {
        loop {
            let boundaries = h.turn_boundaries().await;
            if boundaries.len() >= expected.len() {
                return boundaries;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{agent}'s last turn never reached the journal"));
    assert_eq!(boundaries, expected);
    h.stop().await;
}

#[tokio::test]
async fn codex_takes_a_turn_started_as_the_last_one_ends() {
    hand_off("codex").await;
}

#[tokio::test]
async fn claude_takes_a_turn_started_as_the_last_one_ends() {
    hand_off("claude").await;
}

#[tokio::test]
async fn muse_takes_a_turn_started_as_the_last_one_ends() {
    hand_off("muse").await;
}

#[tokio::test]
async fn grok_takes_a_turn_started_as_the_last_one_ends() {
    hand_off("grok").await;
}
