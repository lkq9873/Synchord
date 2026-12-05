//! What the approval dialog is given to decide with.
//!
//! The production Codex adapter over stdio, against an isolated local
//! app-server fixture. No vendor login, model invocation or subscription usage
//! is involved.
//!
//! The boundary this covers is the product's safety boundary: a title alone
//! ("Apply file changes") names no file, no directory and no host, so a user
//! either approves blind or learns to approve blind. These tests assert that
//! what the app-server actually reports reaches the dialog and the journal, and
//! that an absent field stays absent rather than being invented.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbound, RpcInbox, RpcRequest, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
    inbox: RpcInbox,
    session_id: Value,
}

impl Harness {
    async fn new() -> Self {
        Self::with_prompt("local protocol fixture").await
    }

    async fn with_prompt(prompt: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let fixture = root.path().join("codex-fixture");
        std::fs::write(&fixture, include_str!("fixtures/codex-approval-detail.py")).unwrap();
        std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_CODEX_PATH", fixture)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        let created = rpc(
            &client,
            "session.create",
            json!({"workspacePath":root.path(),"agent":"codex","transport":"native"}),
        )
        .await;
        let session_id = created["snapshot"]["sessionId"].clone();
        rpc(
            &client,
            "turn.start",
            json!({"sessionId":session_id,"prompt":prompt}),
        )
        .await;
        Self {
            root,
            child,
            client,
            inbox,
            session_id,
        }
    }

    /// The next approval the Desktop would be asked to show.
    async fn approval(&mut self) -> RpcRequest {
        timeout(Duration::from_secs(10), async {
            loop {
                match self.inbox.recv().await {
                    Some(RpcInbound::Request(request)) if request.method == "approval.request" => {
                        return request;
                    }
                    Some(RpcInbound::Request(request)) => {
                        panic!("unexpected callback: {request:?}")
                    }
                    None => panic!("daemon ended before the approval"),
                    _ => {}
                }
            }
        })
        .await
        .expect("approval deadline")
    }

    async fn answer(&self, request: RpcRequest, option: &str) {
        self.client
            .respond_success(request.id, json!({"optionId": option}))
            .await
            .unwrap();
    }

    async fn stop(mut self) {
        rpc(&self.client, "agentd.shutdown", json!({})).await;
        let _ = timeout(Duration::from_secs(3), self.child.wait()).await;
    }
}

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Value {
    timeout(Duration::from_secs(10), client.call(method, params))
        .await
        .unwrap()
        .unwrap()
}

/// The four approvals the fixture asks for, in order, with the decision this
/// test returns for each.
async fn walk(h: &mut Harness) -> [Value; 4] {
    let mut seen = Vec::new();
    for decision in ["accept", "decline", "decline", "decline"] {
        let request = h.approval().await;
        seen.push(request.params.clone());
        h.answer(request, decision).await;
    }
    seen.try_into().expect("four approvals")
}

#[tokio::test]
async fn a_patch_approval_names_the_files_and_the_root_it_would_open() {
    let mut h = Harness::new().await;
    let [patch, ..] = walk(&mut h).await;

    // The title was the constant "Apply file changes" before the item's own
    // files were read, which is the one thing a patch approval never said.
    assert_eq!(patch["title"], "main.rs, notes.md");
    assert_eq!(patch["detail"]["tool"]["type"], "file_changes");
    let changes = patch["detail"]["tool"]["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 2);
    assert!(
        changes[0]["path"]
            .as_str()
            .unwrap()
            .ends_with("src/main.rs")
    );
    assert_eq!(changes[0]["change"], "modified");
    assert_eq!(changes[1]["change"], "added");
    // The Agent's own patch, not one Synchord computed.
    assert!(
        changes[0]["diff"]["text"]
            .as_str()
            .unwrap()
            .contains("+let new = 2;")
    );
    assert_eq!(patch["detail"]["reason"], "Write outside the sandbox");
    let escalations = patch["detail"]["escalations"].as_array().unwrap();
    assert_eq!(escalations.len(), 1);
    assert_eq!(escalations[0]["type"], "write_root");
    assert_eq!(escalations[0]["path"], h.root.path().to_str().unwrap());
    h.stop().await;
}

#[tokio::test]
async fn a_command_approval_reports_the_host_and_the_paths_it_would_gain() {
    let mut h = Harness::new().await;
    let [_, network, ..] = walk(&mut h).await;

    assert_eq!(network["detail"]["tool"]["type"], "command");
    assert_eq!(
        network["detail"]["tool"]["command"],
        "curl https://example.test/build"
    );
    // The working directory decides whether this touches the user's repository.
    assert!(
        network["detail"]["tool"]["cwd"]
            .as_str()
            .unwrap()
            .ends_with("/worktree")
    );
    // A command that has not run has no output, exit code or duration, and the
    // dialog must not show a previous attempt's.
    assert!(network["detail"]["tool"]["output"].is_null());
    assert!(network["detail"]["tool"]["exitCode"].is_null());

    let escalations = network["detail"]["escalations"].as_array().unwrap();
    assert_eq!(
        escalations[0],
        json!({"type":"network","host":"example.test","protocol":"https"})
    );
    assert_eq!(
        escalations[1],
        json!({"type":"file_system","path":"/etc/hosts","write":true})
    );
    assert_eq!(
        escalations[2],
        json!({"type":"file_system","path":"/var/log/**","write":false})
    );
    // `deny` narrows the sandbox and grants nothing, so it is not listed as
    // something the user would be handing over.
    assert_eq!(escalations.len(), 3);
    h.stop().await;
}

#[tokio::test]
async fn an_approval_without_a_tracked_item_still_carries_its_own_fields() {
    let mut h = Harness::new().await;
    let [_, _, untracked, _] = walk(&mut h).await;

    assert_eq!(untracked["title"], "rm -rf /tmp/scratch");
    assert_eq!(
        untracked["detail"]["tool"]["command"],
        "rm -rf /tmp/scratch"
    );
    assert_eq!(untracked["detail"]["tool"]["cwd"], "/tmp");
    // Nothing was granted beyond running it once, and an empty list says so
    // rather than a card implying an escalation that was not requested.
    assert!(
        untracked["detail"]["escalations"]
            .as_array()
            .is_none_or(|escalations| escalations.is_empty())
    );
    assert!(untracked["detail"]["reason"].is_null());
    h.stop().await;
}

/// `writeStdin` reuses the command approval method, but its `command` is the
/// text to write into a terminal that is already running. Drawing it as a
/// command line would say the opposite of what the decision is about.
#[tokio::test]
async fn terminal_input_is_shown_as_input_rather_than_as_a_command() {
    let mut h = Harness::new().await;
    let [_, _, _, stdin] = walk(&mut h).await;

    assert_eq!(stdin["title"], "Send input to a running command");
    assert_eq!(stdin["detail"]["tool"]["type"], "text");
    assert_eq!(stdin["detail"]["tool"]["input"]["text"], "  yes\n");
    assert_eq!(
        stdin["detail"]["escalations"][0],
        json!({"type":"terminal_input"})
    );
    h.stop().await;
}

#[tokio::test]
async fn approval_fields_identify_subcommands_and_bound_grants_without_hiding_omissions() {
    let mut h = Harness::with_prompt("approval-boundaries").await;
    let child = h.approval().await;
    assert_eq!(child.params["title"], "echo actual-subcommand");
    assert_eq!(
        child.params["detail"]["tool"]["command"],
        "echo actual-subcommand"
    );
    assert_eq!(
        child.params["detail"]["tool"]["cwd"],
        h.root.path().join("child").to_str().unwrap()
    );
    assert!(
        child.params["detail"]["escalations"].is_null(),
        "null network context is not a grant"
    );
    h.answer(child, "decline").await;

    let many = h.approval().await;
    assert_eq!(
        many.params["detail"]["escalations"]
            .as_array()
            .unwrap()
            .len(),
        16
    );
    assert_eq!(many.params["detail"]["omittedEscalations"], 4);
    h.answer(many, "decline").await;
    let replay = rpc(
        &h.client,
        "session.events",
        json!({"sessionId":h.session_id,"afterSeq":0}),
    )
    .await;
    assert!(
        replay["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|record| record["event"]["detail"]["omittedEscalations"] == 4)
    );
    h.stop().await;
}

#[tokio::test]
async fn the_journal_records_what_was_approved_not_only_that_something_was() {
    let mut h = Harness::new().await;
    walk(&mut h).await;
    // Drain to the end of the turn so every approval is on disk.
    timeout(Duration::from_secs(10), async {
        loop {
            match h.inbox.recv().await {
                Some(RpcInbound::Notification(notification))
                    if notification.method == "session.event"
                        && notification.params["event"]["event"]["type"] == "turn_completed" =>
                {
                    return;
                }
                None => panic!("daemon ended before the turn finished"),
                _ => {}
            }
        }
    })
    .await
    .expect("turn deadline");

    rpc(
        &h.client,
        "session.close",
        json!({"sessionId":h.session_id}),
    )
    .await;
    let replay = rpc(
        &h.client,
        "session.events",
        json!({"sessionId":h.session_id,"afterSeq":0}),
    )
    .await;
    let approvals: Vec<&Value> = replay["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|event| &event["event"])
        .filter(|event| event["type"] == "approval_requested")
        .collect();
    assert_eq!(approvals.len(), 4);
    assert_eq!(approvals[0]["detail"]["tool"]["type"], "file_changes");
    assert_eq!(
        approvals[0]["detail"]["escalations"][0]["type"],
        "write_root"
    );
    assert_eq!(
        approvals[1]["detail"]["tool"]["command"],
        "curl https://example.test/build"
    );
    assert_eq!(
        approvals[1]["detail"]["escalations"][0]["host"],
        "example.test"
    );
    h.stop().await;
}
