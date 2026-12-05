//! Stopping a turn while the Agent waits on the user, through the production
//! service and stand-in CLIs: an approval or a question is pending when the
//! user presses Stop. The dialog goes away, the Agent is answered with a
//! refusal rather than left waiting, the turn ends as stopped, and the
//! conversation takes the next message. Claude Code and Antigravity have
//! their own such tests; these cover Codex, Muse Code and Grok Build. No
//! vendor login, model or account is involved.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, path::Path, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbound, RpcInbox, RpcRequest, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

/// Codex's app-server or Muse Code's MSP host, as `FIXTURE_PROTOCOL` says. A
/// prompt naming an approval asks for one, a prompt naming a question asks
/// one, and any other completes. Every answer to a request of its own goes to
/// `answers.jsonl`, and every decision Muse is sent to `decisions.jsonl`.
const FIXTURE: &str = r#"#!/usr/bin/python3
import sys, json, os
# Synchord asks for a conversation's title in a Muse host of its own, started
# with --disable-shell (muse_title.rs); this stand-in serves conversations.
if '--disable-shell' in sys.argv: sys.exit(0)
mode = os.environ['FIXTURE_PROTOCOL']
root = os.environ['HOME']
if '--version' in sys.argv:
    print('0.155.1' if mode == 'codex' else '1.3.0')
    sys.exit(0)
native = 'native'
turn = None
turns = 0
questions = [{'id': 'style', 'header': 'Style', 'question': 'Which style?', 'isOther': True,
              'options': [{'label': 'A'}, {'label': 'B'}]}]

def send(value):
    print(json.dumps(value), flush=True)

def reply(request, value):
    send({'jsonrpc': '2.0', 'id': request['id'], 'result': value})

def notify(method, params):
    send({'jsonrpc': '2.0', 'method': method, 'params': params})

def log(name, value):
    with open(os.path.join(root, name), 'a') as out:
        out.write(json.dumps(value) + '\n')

def complete(status):
    if mode == 'codex':
        notify('turn/completed', {'threadId': native, 'turn': {'id': turn, 'status': status}})
    else:
        notify('turn/completed', {'sessionId': native, 'turnId': turn, 'terminal': status})

def wait_on_user(text):
    if 'approval' in text:
        if mode == 'codex':
            notify('item/started', {'threadId': native, 'turnId': turn, 'item': {
                'type': 'commandExecution', 'id': 'cmd', 'command': 'rm -rf build', 'cwd': root,
                'status': 'inProgress'}})
            send({'jsonrpc': '2.0', 'id': 'approval-1', 'method': 'item/commandExecution/requestApproval',
                  'params': {'threadId': native, 'turnId': turn, 'itemId': 'cmd', 'command': 'rm -rf build',
                             'cwd': root, 'availableDecisions': ['accept', 'decline']}})
        else:
            notify('approval/requested', {
                'sessionId': native, 'turnId': turn, 'approvalId': 'approval-1', 'toolName': 'shell',
                'currentRequirementId': {'approvalId': 'approval-1', 'sourceIndex': 0},
                'availableChoices': [{'choiceId': 'allow', 'label': 'Allow', 'decision': 'approved'},
                                     {'choiceId': 'deny', 'label': 'Deny', 'decision': 'denied'}]})
    elif 'question' in text:
        if mode == 'codex':
            send({'jsonrpc': '2.0', 'id': 'question-1', 'method': 'item/tool/requestUserInput',
                  'params': {'threadId': native, 'turnId': turn, 'questions': questions}})
        else:
            notify('userInput/requested', {'sessionId': native, 'turnId': turn, 'userInputId': 'input-1',
                                           'questions': [{**questions[0], 'selection': {'mode': 'single'}}]})
    else:
        complete('completed')

for line in sys.stdin:
    request = json.loads(line)
    method = request.get('method')
    params = request.get('params', {})
    if method is None:
        log('answers.jsonl', {'id': request.get('id'), 'result': request.get('result'),
                              'error': request.get('error')})
        continue
    if mode == 'codex':
        if method == 'initialize':
            reply(request, {'userAgent': 'stop-while-pending fixture'})
        elif method == 'model/list':
            reply(request, {'data': [{'model': 'fixture', 'displayName': 'Fixture', 'defaultReasoningEffort': 'low',
                                      'supportedReasoningEfforts': [{'reasoningEffort': 'low'}]}]})
        elif method in ('thread/start', 'thread/resume'):
            reply(request, {'thread': {'id': native, 'status': {'type': 'idle'}}, 'model': 'fixture',
                            'approvalPolicy': 'on-request', 'approvalsReviewer': 'user',
                            'sandbox': {'type': 'workspaceWrite'}})
        elif method == 'thread/goal/get':
            reply(request, {'goal': None})
        elif method == 'turn/start':
            turns += 1
            turn = f'turn-{turns}'
            reply(request, {'turn': {'id': turn, 'status': 'inProgress'}})
            notify('turn/started', {'threadId': native, 'turn': {'id': turn, 'status': 'inProgress'}})
            wait_on_user(params['input'][0]['text'])
        elif method == 'turn/interrupt':
            reply(request, {})
            complete('interrupted')
        elif 'id' in request:
            reply(request, {})
    else:
        if method == 'initialize':
            reply(request, {'schema': {'version': 1}, 'serverInfo': {'version': '1.3.0'}})
        elif method == 'session/start':
            reply(request, {'session': {'sessionId': native, 'modelId': 'fixture',
                                        'approvalMode': {'mode': 'promptUnmatched'}}})
        elif method == 'model/list':
            reply(request, {'models': [{'modelId': 'fixture'}]})
        elif method == 'turn/start':
            turn = params['commandId']
            reply(request, {'turnId': turn, 'status': 'accepted', 'disposition': 'started'})
            wait_on_user(params['input'][0]['text'])
        elif method == 'turn/interrupt':
            log('cancels.jsonl', {'method': method, 'params': params})
            reply(request, {'turnId': turn, 'status': 'accepted'})
            complete('cancelled')
        elif method == 'userInput/interrupt':
            log('decisions.jsonl', {'method': method, 'params': params})
            if os.environ.get('MUSE_REFUSE_INTERRUPT') == '1':
                send({'jsonrpc': '2.0', 'id': request['id'],
                      'error': {'code': -32056, 'message': 'already settled',
                                'data': {'kind': 'userInputAlreadySettled'}}})
            else:
                reply(request, {'status': 'accepted', 'userInputId': params.get('userInputId')})
                notify('userInput/settled', {'sessionId': native, 'turnId': turn,
                                             'userInputId': params.get('userInputId'), 'outcome': 'interrupted'})
                complete('cancelled')
        elif method in ('approval/decide', 'userInput/cancel', 'userInput/answer'):
            log('decisions.jsonl', {'method': method, 'params': params})
            reply(request, {'status': 'accepted'})
        elif 'id' in request:
            reply(request, {})
"#;

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
    inbox: RpcInbox,
}

impl Harness {
    async fn new(protocol: &str) -> Self {
        Self::with_env(protocol, &[]).await
    }

    async fn with_env(protocol: &str, extra: &[(&str, &str)]) -> Self {
        let root = tempfile::tempdir().unwrap();
        let fixture = root.path().join("agent-fixture");
        let grok = root.path().join("grok-fixture");
        for (path, source) in [
            (&fixture, FIXTURE),
            (&grok, include_str!("fixtures/grok-permission-modes.py")),
        ] {
            std::fs::write(path, source).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
        command
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_CODEX_PATH", &fixture)
            .env("SYNCHORD_MUSE_PATH", &fixture)
            .env("SYNCHORD_GROK_PATH", &grok)
            .env("SYNCHORD_CLAUDE_PATH", root.path().join("missing-claude"))
            .env("SYNCHORD_ANTIGRAVITY_PATH", root.path().join("missing-agy"))
            .env("FIXTURE_PROTOCOL", protocol)
            .env("SYNCHORD_SESSION_LAUNCH_TIMEOUT_MS", "20000");
        for (name, value) in extra {
            command.env(name, value);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        Self {
            root,
            child,
            client,
            inbox,
        }
    }

    async fn rpc(&self, method: &str, params: Value) -> Value {
        timeout(Duration::from_secs(30), self.client.call(method, params))
            .await
            .unwrap_or_else(|_| panic!("{method} deadline"))
            .unwrap_or_else(|error| panic!("{method} failed: {error}"))
    }

    async fn create(&self, agent: &str, transport: &str, mode: &str) -> Value {
        self.rpc(
            "session.create",
            json!({"workspacePath": self.root.path(), "agent": agent, "transport": transport,
                   "permissionMode": mode}),
        )
        .await["snapshot"]["sessionId"]
            .clone()
    }

    async fn start_turn(&self, session: &Value, prompt: &str) -> Value {
        self.rpc(
            "turn.start",
            json!({"sessionId": session, "prompt": prompt}),
        )
        .await["turnId"]
            .clone()
    }

    /// The next request the service makes of the desktop with `method`,
    /// answering any other.
    async fn request(&mut self, method: &str) -> RpcRequest {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let inbound = timeout(
                deadline.saturating_duration_since(tokio::time::Instant::now()),
                self.inbox.recv(),
            )
            .await
            .unwrap_or_else(|_| panic!("no {method}"))
            .expect("the service closed");
            if let RpcInbound::Request(request) = inbound {
                if request.method == method {
                    return request;
                }
                let _ = self
                    .client
                    .respond_error(request.id, -32601, "not handled by this test")
                    .await;
            }
        }
    }

    /// The next notification with `method`.
    async fn notification(&mut self, method: &str) -> Value {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let inbound = timeout(
                deadline.saturating_duration_since(tokio::time::Instant::now()),
                self.inbox.recv(),
            )
            .await
            .unwrap_or_else(|_| panic!("no {method}"))
            .expect("the service closed");
            match inbound {
                RpcInbound::Notification(notification) if notification.method == method => {
                    return notification.params;
                }
                RpcInbound::Request(request) => {
                    let _ = self
                        .client
                        .respond_error(request.id, -32601, "not handled by this test")
                        .await;
                }
                _ => {}
            }
        }
    }

    async fn completion(&self, session: &Value, turn: &Value) -> Value {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let events = self
                .rpc(
                    "session.events",
                    json!({"sessionId": session, "afterSeq": 0}),
                )
                .await;
            if let Some(event) = events["events"].as_array().unwrap().iter().find(|event| {
                event["turnId"] == *turn && event["event"]["type"] == "turn_completed"
            }) {
                return event["event"].clone();
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "turn {turn} never completed"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// What the stand-in wrote to `name` once there is a line of it.
    async fn logged(&self, name: &str) -> Vec<Value> {
        let path = self.root.path().join(name);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let lines = read_lines(&path);
            if !lines.is_empty() {
                return lines;
            }
            assert!(tokio::time::Instant::now() < deadline, "nothing in {name}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn stop(mut self) {
        let _ = self.client.call("agentd.shutdown", json!({})).await;
        let _ = timeout(Duration::from_secs(5), self.child.wait()).await;
    }
}

fn read_lines(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// Stop while `request` waits on the user: the dialog `dismissal` names goes
/// away and the turn ends as stopped.
async fn stop_while(
    h: &mut Harness,
    session: &Value,
    prompt: &str,
    request: &str,
    dismissal: &str,
    id: &str,
) {
    let turn = h.start_turn(session, prompt).await;
    let asked = h.request(request).await;
    h.rpc("turn.cancel", json!({"sessionId": session, "turnId": turn}))
        .await;
    let dismissed = h.notification(dismissal).await;
    assert_eq!(dismissed[id], asked.params[id], "{dismissed}");
    assert_eq!(h.completion(session, &turn).await["status"], "cancelled");
    // A late answer to the dialog changes nothing.
    let _ = h
        .client
        .respond_success(asked.id, json!({"optionId": "accept"}))
        .await;
}

/// The conversation takes the next message after a stop.
async fn next_message_completes(h: &Harness, session: &Value) {
    let turn = h.start_turn(session, "Carry on.").await;
    assert_eq!(h.completion(session, &turn).await["status"], "completed");
}

#[tokio::test]
async fn stopping_codex_with_a_pending_approval_declines_it() {
    let mut h = Harness::new("codex").await;
    let session = h.create("codex", "native", "read-only").await;
    stop_while(
        &mut h,
        &session,
        "Ask for approval.",
        "approval.request",
        "approval.dismiss",
        "approvalId",
    )
    .await;
    let answers = h.logged("answers.jsonl").await;
    assert_eq!(answers[0]["id"], "approval-1");
    assert_eq!(answers[0]["result"], json!({"decision": "decline"}));
    next_message_completes(&h, &session).await;
    h.stop().await;
}

#[tokio::test]
async fn stopping_codex_with_a_pending_question_cancels_it() {
    let mut h = Harness::new("codex").await;
    let session = h.create("codex", "native", "read-only").await;
    stop_while(
        &mut h,
        &session,
        "Ask a question.",
        "input.request",
        "input.dismiss",
        "requestId",
    )
    .await;
    // Answered, not left pending: with no answer chosen.
    let answers = h.logged("answers.jsonl").await;
    assert_eq!(answers[0]["id"], "question-1", "{answers:?}");
    assert!(
        answers[0]["result"]["answers"]
            .as_object()
            .is_none_or(|answers| answers.is_empty()),
        "{answers:?}"
    );
    next_message_completes(&h, &session).await;
    h.stop().await;
}

#[tokio::test]
async fn stopping_muse_with_a_pending_approval_denies_it() {
    let mut h = Harness::new("muse").await;
    let session = h.create("muse", "msp", "promptUnmatched").await;
    stop_while(
        &mut h,
        &session,
        "Ask for approval.",
        "approval.request",
        "approval.dismiss",
        "approvalId",
    )
    .await;
    let decisions = h.logged("decisions.jsonl").await;
    assert_eq!(decisions[0]["method"], "approval/decide");
    assert_eq!(decisions[0]["params"]["approvalId"], "approval-1");
    assert_eq!(decisions[0]["params"]["choiceId"], "deny");
    next_message_completes(&h, &session).await;
    h.stop().await;
}

#[tokio::test]
async fn stopping_muse_with_a_pending_question_interrupts_it() {
    let mut h = Harness::new("muse").await;
    let session = h.create("muse", "msp", "promptUnmatched").await;
    stop_while(
        &mut h,
        &session,
        "Ask a question.",
        "input.request",
        "input.dismiss",
        "requestId",
    )
    .await;
    // The designed gesture, not an interrupt plus an interrupt: the prompt
    // settles as interrupted and the turn stops with it, so `turn/interrupt`
    // is never sent and no `userInput/cancel` follows it.
    let decisions = h.logged("decisions.jsonl").await;
    assert_eq!(decisions.len(), 1, "{decisions:?}");
    assert_eq!(decisions[0]["method"], "userInput/interrupt");
    assert_eq!(decisions[0]["params"]["userInputId"], "input-1");
    assert!(
        read_lines(&h.root.path().join("cancels.jsonl")).is_empty(),
        "turn/interrupt must not follow an accepted interrupt"
    );
    next_message_completes(&h, &session).await;
    h.stop().await;
}

#[tokio::test]
async fn stopping_muse_with_a_settled_question_falls_back_to_interrupt() {
    let mut h = Harness::with_env("muse", &[("MUSE_REFUSE_INTERRUPT", "1")]).await;
    let session = h.create("muse", "msp", "promptUnmatched").await;
    stop_while(
        &mut h,
        &session,
        "Ask a question.",
        "input.request",
        "input.dismiss",
        "requestId",
    )
    .await;
    // The interrupt lost its race (the prompt settled first); the plain
    // interrupt still stops the turn.
    let decisions = h.logged("decisions.jsonl").await;
    assert_eq!(decisions[0]["method"], "userInput/interrupt");
    let cancels = h.logged("cancels.jsonl").await;
    assert_eq!(cancels.len(), 1, "{cancels:?}");
    assert_eq!(cancels[0]["method"], "turn/interrupt");
    assert!(cancels[0]["params"].get("retract").is_none(), "{cancels:?}");
    next_message_completes(&h, &session).await;
    h.stop().await;
}

#[tokio::test]
async fn stopping_grok_with_a_pending_approval_cancels_it() {
    let mut h = Harness::new("grok").await;
    let session = h.create("grok", "acp", "default").await;
    stop_while(
        &mut h,
        &session,
        "write note.txt",
        "approval.request",
        "approval.dismiss",
        "approvalId",
    )
    .await;
    // ACP asks a client that cancels to answer every pending permission
    // with `cancelled`.
    let answers = h.logged("grok-answers.jsonl").await;
    assert_eq!(
        answers[0]["result"]["outcome"],
        json!({"outcome": "cancelled"})
    );
    assert!(!h.root.path().join("note.txt").exists());
    next_message_completes(&h, &session).await;
    h.stop().await;
}
