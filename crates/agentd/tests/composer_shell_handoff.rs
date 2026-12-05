//! What a `!` command printed reaches the Agent with the
//! person's next message (the composer says so), also in a conversation that
//! has been worked in. The production service, a Claude Code stand-in, a
//! temporary folder and `echo`; no vendor login, model or account.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, path::PathBuf, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbound, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

/// Logs each message it is sent; answers `flood N` with N text deltas (a long
/// reply as it streams) and anything else with one.
const CLAUDE: &str = r#"#!/usr/bin/python3
import json
import os
import sys

if '--version' in sys.argv:
    print('2.1.280 (Claude Code)')
    sys.exit(0)


def send(value):
    print(json.dumps(value), flush=True)


for line in sys.stdin:
    try:
        frame = json.loads(line)
    except ValueError:
        continue
    if frame.get('type') == 'control_request':
        first = frame.get('request', {}).get('subtype') == 'initialize'
        body = {'models': [{'value': 'default', 'displayName': 'Stand-in'}]} if first else {}
        send({'type': 'control_response',
              'response': {'subtype': 'success', 'request_id': frame.get('request_id'), 'response': body}})
        continue
    if frame.get('type') != 'user':
        continue
    content = frame.get('message', {}).get('content', '')
    if isinstance(content, list):
        content = '\n'.join(block.get('text', '') for block in content if isinstance(block, dict))
    with open(os.path.join(os.environ['HOME'], 'claude-user.jsonl'), 'a') as out:
        out.write(json.dumps({'text': content}) + '\n')
    words = content.split()
    count = int(words[1]) if len(words) > 1 and words[0] == 'flood' else 1
    for index in range(count):
        send({'type': 'stream_event', 'event': {'delta': {'type': 'text_delta', 'text': f'word{index} '}}})
    send({'type': 'result', 'subtype': 'success', 'result': 'done', 'is_error': False, 'stop_reason': 'end_turn'})
    send({'type': 'system', 'subtype': 'session_state_changed', 'state': 'idle'})
"#;

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
}

impl Harness {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let claude = root.path().join("claude");
        std::fs::write(&claude, CLAUDE).unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::create_dir_all(root.path().join("work")).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_CLAUDE_PATH", &claude)
            .env("SYNCHORD_CODEX_PATH", root.path().join("missing-codex"))
            .env("SYNCHORD_GROK_PATH", root.path().join("missing-grok"))
            .env("SYNCHORD_MUSE_PATH", root.path().join("missing-muse"))
            .env("SYNCHORD_ANTIGRAVITY_PATH", root.path().join("missing-agy"))
            .env("SYNCHORD_SESSION_LAUNCH_TIMEOUT_MS", "20000")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, mut inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        let answers = client.clone();
        tokio::spawn(async move {
            while let Some(inbound) = inbox.recv().await {
                // Full access, Claude Code's default: nothing here is asked.
                if let RpcInbound::Request(request) = inbound {
                    let _ = answers
                        .respond_error(request.id, -32601, "not handled by this test")
                        .await;
                }
            }
        });
        Self {
            root,
            child,
            client,
        }
    }

    fn workspace(&self) -> PathBuf {
        self.root.path().join("work")
    }

    async fn rpc(&self, method: &str, params: Value) -> Value {
        timeout(Duration::from_secs(30), self.client.call(method, params))
            .await
            .unwrap_or_else(|_| panic!("{method} deadline"))
            .unwrap_or_else(|error| panic!("{method} failed: {error}"))
    }

    /// Every recorded event, read page by page.
    async fn events(&self, session: &Value) -> Vec<Value> {
        let mut all = Vec::new();
        let mut after = 0;
        loop {
            let page = self
                .rpc(
                    "session.events",
                    json!({"sessionId": session, "afterSeq": after}),
                )
                .await;
            let events = page["events"].as_array().cloned().unwrap_or_default();
            let Some(last) = events.last().and_then(|event| event["seq"].as_u64()) else {
                return all;
            };
            after = last;
            all.extend(events);
            if page["hasMore"] != true {
                return all;
            }
        }
    }

    /// Send one message and wait for its turn to end; how it ended.
    async fn turn(&self, session: &Value, prompt: &str) -> Value {
        let turn = self
            .rpc(
                "turn.start",
                json!({"sessionId": session, "prompt": prompt}),
            )
            .await["turnId"]
            .clone();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(event) =
                self.events(session).await.into_iter().find(|event| {
                    event["turnId"] == turn && event["event"]["type"] == "turn_completed"
                })
            {
                return event["event"].clone();
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the turn of {prompt:?} never completed"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// What the stand-in was sent as the person's messages, oldest first.
    fn sent(&self) -> Vec<String> {
        std::fs::read_to_string(self.root.path().join("claude-user.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| {
                serde_json::from_str::<Value>(line).unwrap()["text"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect()
    }

    async fn stop(mut self) {
        let _ = timeout(
            Duration::from_secs(10),
            self.client.call("agentd.shutdown", json!({})),
        )
        .await;
        let _ = timeout(Duration::from_secs(5), self.child.wait()).await;
    }
}

/// The composer tells the person that the Agent sees a `!` command's output
/// with their next message. The hand-over reads one page of the record (the
/// first 1024 events of the newest 16 turns) and never asks for the rest, so
/// once those turns hold more than a page -- one long reply does it -- the
/// command that just ran is past the page's end and the Agent is sent the
/// message alone.
#[tokio::test]
async fn a_commands_output_reaches_the_agent_after_a_long_reply() {
    let h = Harness::new().await;
    let session = h
        .rpc(
            "session.create",
            json!({"workspacePath": h.workspace(), "agent": "claude", "transport": "native"}),
        )
        .await["snapshot"]["sessionId"]
        .clone();

    // In a new conversation the next message carries what the command printed.
    let ran = h.turn(&session, "!echo first-marker").await;
    assert_eq!(ran["status"], "completed", "{ran}");
    h.turn(&session, "What did it print?").await;
    let sent = h.sent();
    assert!(
        sent.last()
            .is_some_and(|text| text.contains("first-marker")),
        "a short conversation hands the output over: {sent:?}"
    );

    // One long reply: more recorded events than a page of the record holds.
    h.turn(&session, "flood 1100").await;
    let recorded = h.events(&session).await.len();
    assert!(recorded > 1100, "the long reply recorded {recorded} events");

    let ran = h.turn(&session, "!echo second-marker").await;
    assert_eq!(ran["status"], "completed", "{ran}");
    h.turn(&session, "And what did that one print?").await;
    let sent = h.sent();
    let last = sent.last().cloned().unwrap_or_default();
    assert!(
        last.contains("second-marker"),
        "the message after the command was sent without the command's output: {last:?}"
    );
    h.stop().await;
}

/// The same page also ends before the long turn's own end, which is what
/// marks an earlier command's output as handed over. After the next command
/// the earlier output is sent to the Agent a second time, as the terminal
/// results the person's message is about.
#[tokio::test]
async fn an_output_already_handed_over_is_not_sent_again_for_the_next_command() {
    let h = Harness::new().await;
    let session = h
        .rpc(
            "session.create",
            json!({"workspacePath": h.workspace(), "agent": "claude", "transport": "native"}),
        )
        .await["snapshot"]["sessionId"]
        .clone();
    let ran = h.turn(&session, "!echo old-marker").await;
    assert_eq!(ran["status"], "completed", "{ran}");
    // The long reply's own message carries the output: handed over once.
    h.turn(&session, "flood 1100").await;
    let sent = h.sent();
    assert!(
        sent.last().is_some_and(|text| text.contains("old-marker")),
        "{sent:?}"
    );

    let ran = h.turn(&session, "!echo new-marker").await;
    assert_eq!(ran["status"], "completed", "{ran}");
    h.turn(&session, "And what did that one print?").await;
    let sent = h.sent();
    let last = sent.last().cloned().unwrap_or_default();
    assert!(
        !last.contains("old-marker"),
        "the earlier command's output was handed over again: {last:?}"
    );
    h.stop().await;
}
