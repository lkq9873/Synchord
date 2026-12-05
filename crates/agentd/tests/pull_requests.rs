#![cfg(unix)]
//! RPC integration tests GitHub PR review workspace, bounded read model,
//! explicit conversation fix follow-through, and confirmed remote write actions.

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
    time::timeout,
};

const FAKE_GH_SCRIPT: &str = r#"#!/usr/bin/env python3
import json
import os
import sys

log_path = os.environ.get("GH_TEST_LOG")
if log_path:
    with open(log_path, "a", encoding="utf-8") as fh:
        fh.write(json.dumps({"cwd": os.getcwd(), "args": sys.argv[1:]}) + "\n")

args = sys.argv[1:]
auth_mode = os.environ.get("GH_TEST_AUTH", "1")
head_oid = os.environ.get("GH_TEST_HEAD_OID", "1111111111111111111111111111111111111111")

if args[:2] == ["auth", "status"]:
    if auth_mode != "1":
        sys.stderr.write("You are not logged into any GitHub hosts. Token ghp_secret1234567890abcdef was rejected.\n")
        sys.exit(1)
    sys.stdout.write("github.com\n  ✓ Logged in to github.com account lkq9873 (/tmp/never-read/hosts.yml)\n  - Active account: true\n")
    sys.exit(0)

if auth_mode != "1":
    sys.stderr.write("not authenticated\n")
    sys.exit(1)

if args[:2] == ["pr", "list"]:
    limit = 30
    if "--limit" in args:
        idx = args.index("--limit")
        if idx + 1 < len(args):
            limit = int(args[idx + 1])
    items = [
        {
            "number": 42,
            "title": "feat: add bounded PR review workspace",
            "state": "OPEN",
            "isDraft": False,
            "url": "https://github.com/acme/widgets/pull/42",
            "author": {"login": "lkq9873", "name": "LKQ"},
            "baseRefName": "main",
            "headRefName": "feat/pr-workspace",
            "headRefOid": head_oid,
            "createdAt": "2026-10-17T08:00:00Z",
            "updatedAt": "2026-10-17T09:30:00Z",
            "additions": 48,
            "deletions": 12,
            "changedFiles": 2,
            "reviewDecision": "CHANGES_REQUESTED",
            "reviewRequests": [{"login": "reviewer-one"}],
        },
        {
            "number": 43,
            "title": "fix: handle check run log tails",
            "state": "OPEN",
            "isDraft": True,
            "url": "https://github.com/acme/widgets/pull/43",
            "author": {"login": "teammate", "name": "Teammate"},
            "baseRefName": "main",
            "headRefName": "fix/check-logs",
            "headRefOid": "2222222222222222222222222222222222222222",
            "createdAt": "2026-10-17T07:00:00Z",
            "updatedAt": "2026-10-17T09:00:00Z",
            "additions": 15,
            "deletions": 3,
            "changedFiles": 1,
            "reviewDecision": "REVIEW_REQUIRED",
            "reviewRequests": [{"login": "lkq9873"}],
        },
    ]
    sys.stdout.write(json.dumps(items[:limit]))
    sys.exit(0)

if args[:2] == ["pr", "view"]:
    number = int(args[2])
    detail = {
        "number": number,
        "title": "feat: add bounded PR review workspace",
        "body": "Implements G08 bounded read model and follow-through.",
        "state": "OPEN",
        "isDraft": False,
        "url": f"https://github.com/acme/widgets/pull/{number}",
        "author": {"login": "lkq9873", "name": "LKQ"},
        "baseRefName": "main",
        "headRefName": "feat/pr-workspace",
        "headRefOid": head_oid,
        "createdAt": "2026-10-17T08:00:00Z",
        "updatedAt": "2026-10-17T09:30:00Z",
        "mergedAt": None,
        "closedAt": None,
        "mergeable": "MERGEABLE",
        "mergeStateStatus": "BLOCKED",
        "reviewDecision": "CHANGES_REQUESTED",
        "reviewRequests": [{"login": "reviewer-one"}],
        "additions": 48,
        "deletions": 12,
        "changedFiles": 2,
        "files": [
            {"path": "src/lib.rs", "additions": 30, "deletions": 10},
            {"path": "src/extra.rs", "additions": 18, "deletions": 2},
        ],
        "comments": [
            {
                "id": "IC_kwDO1",
                "author": {"login": "pm-user"},
                "authorAssociation": "MEMBER",
                "body": "Please make sure stale head SHAs are rejected before merge.",
                "createdAt": "2026-10-17T08:45:00Z",
                "url": f"https://github.com/acme/widgets/pull/{number}#issuecomment-1",
            }
        ],
        "reviews": [
            {
                "id": "PRR_kwDO1",
                "author": {"login": "reviewer-one"},
                "authorAssociation": "Collaborator",
                "state": "CHANGES_REQUESTED",
                "body": "Needs a guard on empty check ids and unit test coverage.",
                "submittedAt": "2026-10-17T09:00:00Z",
                "commit": {"oid": head_oid},
            }
        ],
        "statusCheckRollup": [
            {
                "__typename": "CheckRun",
                "name": "test-suite",
                "workflowName": "CI",
                "status": "COMPLETED",
                "conclusion": "SUCCESS",
                "startedAt": "2026-10-17T09:01:00Z",
                "completedAt": "2026-10-17T09:05:00Z",
                "detailsUrl": "https://github.com/acme/widgets/actions/runs/9001/job/7000",
            },
            {
                "__typename": "CheckRun",
                "name": "clippy",
                "workflowName": "CI",
                "status": "COMPLETED",
                "conclusion": "FAILURE",
                "startedAt": "2026-10-17T09:01:00Z",
                "completedAt": "2026-10-17T09:04:00Z",
                "detailsUrl": "https://github.com/acme/widgets/actions/runs/9001/job/7001",
            },
        ],
    }
    sys.stdout.write(json.dumps(detail))
    sys.exit(0)

if args[:2] == ["pr", "diff"]:
    diff_lines = [
        "diff --git a/src/lib.rs b/src/lib.rs\n",
        "index 1111111..2222222 100644\n",
        "--- a/src/lib.rs\n",
        "+++ b/src/lib.rs\n",
        "@@ -10,4 +10,6 @@\n",
        " pub fn compute(input: i32) -> i32 {\n",
        "-    input - 1\n",
        "+    // updated calculation\n",
        "+    input + 1\n",
        " }\n",
        "diff --git a/src/extra.rs b/src/extra.rs\n",
        "index 3333333..4444444 100644\n",
        "--- a/src/extra.rs\n",
        "+++ b/src/extra.rs\n",
        "@@ -1,3 +1,5 @@\n",
        " pub fn helper() -> &'static str {\n",
        "+    // extra context line for paging\n",
        "     \"ok\"\n",
        " }\n",
    ]
    sys.stdout.write("".join(diff_lines))
    sys.exit(0)

if args[:2] == ["run", "view"]:
    sys.stdout.write(
        "clippy\tRun cargo clippy\t2026-10-17T09:03:50Z Checking widgets v0.1.0\n"
        "clippy\tRun cargo clippy\t2026-10-17T09:03:55Z error: unused variable `x` at src/lib.rs:12\n"
        "clippy\tRun cargo clippy\t2026-10-17T09:03:56Z token ghp_secret9876543210fedcba should be redacted\n"
        "clippy\tRun cargo clippy\t2026-10-17T09:03:59Z error: could not compile `widgets` due to 1 previous error\n"
    )
    sys.exit(0)

if args[:1] == ["api"]:
    endpoint = args[-1]
    if "/pulls/" in endpoint and "/comments" in endpoint:
        comments = [
            {
                "id": 501,
                "pull_request_review_id": 801,
                "in_reply_to_id": None,
                "path": "src/lib.rs",
                "diff_hunk": "@@ -10,4 +10,6 @@\n pub fn compute(input: i32) -> i32 {\n-    input - 1\n+    input + 1",
                "line": 12,
                "start_line": None,
                "original_line": 12,
                "original_start_line": None,
                "side": "RIGHT",
                "start_side": None,
                "user": {"login": "reviewer-one"},
                "body": "Use checked_add here so i32::MAX does not overflow.",
                "created_at": "2026-10-17T08:55:00Z",
                "updated_at": "2026-10-17T08:55:00Z",
                "commit_id": head_oid,
                "html_url": "https://github.com/acme/widgets/pull/42#discussion_r501",
            },
            {
                "id": 502,
                "pull_request_review_id": 802,
                "in_reply_to_id": 501,
                "path": "src/lib.rs",
                "diff_hunk": "@@ -10,4 +10,6 @@\n pub fn compute(input: i32) -> i32 {\n-    input - 1\n+    input + 1",
                "line": 12,
                "start_line": None,
                "original_line": 12,
                "original_start_line": None,
                "side": "RIGHT",
                "start_side": None,
                "user": {"login": "lkq9873"},
                "body": "Will switch to saturating_add.",
                "created_at": "2026-10-17T08:58:00Z",
                "updated_at": "2026-10-17T08:58:00Z",
                "commit_id": head_oid,
                "html_url": "https://github.com/acme/widgets/pull/42#discussion_r502",
            },
        ]
        sys.stdout.write(json.dumps(comments))
        sys.exit(0)
    if endpoint == "user":
        sys.stdout.write(json.dumps({"login": "lkq9873"}))
        sys.exit(0)

if args[:2] == ["pr", "comment"]:
    number = args[2]
    sys.stdout.write(f"https://github.com/acme/widgets/pull/{number}#issuecomment-999\n")
    sys.exit(0)

if args[:2] == ["pr", "review"]:
    sys.stdout.write("Reviewed pull request\n")
    sys.exit(0)

if args[:2] == ["pr", "merge"]:
    sys.stdout.write("Merged pull request\n")
    sys.exit(0)

sys.stderr.write(f"unexpected gh arguments: {args}\n")
sys.exit(1)
"#;

fn git(repo: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("HOME", repo)
        .output()
        .expect("git command");
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn init_repo_on_branch(repo: &Path, branch: &str, remote_url: &str) -> String {
    std::fs::create_dir_all(repo).unwrap();
    git(repo, &["init", "-q"]);
    git(repo, &["config", "user.email", "fixture@example.invalid"]);
    git(repo, &["config", "user.name", "Fixture"]);
    git(repo, &["checkout", "-q", "-b", branch]);
    std::fs::create_dir_all(repo.join("src")).unwrap();
    std::fs::write(
        repo.join("src/lib.rs"),
        "pub fn compute(input: i32) -> i32 {\n    input + 1\n}\n",
    )
    .unwrap();
    git(repo, &["add", "src/lib.rs"]);
    git(repo, &["commit", "-qm", "Initial commit"]);
    git(repo, &["remote", "add", "origin", remote_url]);
    git(repo, &["rev-parse", "HEAD"])
}

fn write_executable(path: &Path, content: &str) {
    std::fs::write(path, content).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

async fn launch_agentd(
    root: &Path,
    gh_path: &Path,
    auth_mode: &str,
    head_oid: &str,
    gh_log: &Path,
) -> (Child, RpcClient) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
    command
        .arg("--stdio")
        .env_clear()
        .env("HOME", root)
        .env("PATH", "/usr/bin:/bin")
        .env("SYNCHORD_STATE_DIR", root.join("state"))
        .env("SYNCHORD_GH_PATH", gh_path)
        .env("GH_TEST_AUTH", auth_mode)
        .env("GH_TEST_HEAD_OID", head_oid)
        .env("GH_TEST_LOG", gh_log);
    for agent in [
        "CODEX",
        "CLAUDE",
        "MUSE",
        "GROK",
        "ANTIGRAVITY",
        "ANTIGRAVITY_SERVER",
    ] {
        command.env(
            format!("SYNCHORD_{agent}_PATH"),
            root.join("must-not-launch"),
        );
    }
    if root.join("codex").exists() {
        command.env("SYNCHORD_CODEX_PATH", root.join("codex"));
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (rpc, mut inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    tokio::spawn(async move { while inbox.recv().await.is_some() {} });
    (child, rpc)
}

async fn call(rpc: &RpcClient, method: &str, params: Value) -> Result<Value, String> {
    timeout(Duration::from_secs(20), rpc.call(method, params))
        .await
        .unwrap()
        .map_err(|error| error.to_string())
}

async fn stop(child: &mut Child, rpc: &RpcClient) {
    call(rpc, "agentd.shutdown", json!({})).await.unwrap();
    child.wait().await.unwrap();
}

fn read_gh_log(gh_log: &Path) -> Vec<Value> {
    let Ok(raw) = std::fs::read_to_string(gh_log) else {
        return Vec::new();
    };
    raw.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[tokio::test]
async fn reports_missing_or_unauthenticated_gh_without_auto_login() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let workspace = root.join("repo");
    let head_oid = init_repo_on_branch(
        &workspace,
        "feat/pr-workspace",
        "https://github.com/acme/widgets.git",
    );
    write_executable(&root.join("codex"), include_str!("fixtures/run-codex.py"));
    let gh_script = root.join("fake-gh");
    write_executable(&gh_script, FAKE_GH_SCRIPT);
    let gh_log = root.join("gh-log.jsonl");

    // 1. Missing gh executable
    let (mut child, rpc) =
        launch_agentd(root, &root.join("nonexistent-gh"), "1", &head_oid, &gh_log).await;
    let session_id = call(
        &rpc,
        "session.create",
        json!({"agent":"codex","transport":"native","workspacePath":workspace,"model":"fixture"}),
    )
    .await
    .unwrap()["snapshot"]["sessionId"]
        .clone();

    let list_missing = call(&rpc, "git.pr.list", json!({"sessionId": session_id}))
        .await
        .unwrap();
    assert_eq!(list_missing["available"], false);
    assert_eq!(list_missing["ghAvailable"], false);
    assert_eq!(list_missing["ghAuthenticated"], false);
    assert_eq!(list_missing["unavailableReason"], "gh_not_installed");

    let get_missing_err = call(
        &rpc,
        "git.pr.get",
        json!({"sessionId": session_id, "number": 42}),
    )
    .await
    .unwrap_err();
    assert!(
        get_missing_err.contains("not installed"),
        "expected missing gh message, got: {get_missing_err}"
    );
    stop(&mut child, &rpc).await;

    // 2. Installed but unauthenticated gh executable
    let (mut child, rpc) = launch_agentd(root, &gh_script, "0", &head_oid, &gh_log).await;
    let list_unauth = call(&rpc, "git.pr.list", json!({"sessionId": session_id}))
        .await
        .unwrap();
    assert_eq!(list_unauth["available"], false);
    assert_eq!(list_unauth["ghAvailable"], true);
    assert_eq!(list_unauth["ghAuthenticated"], false);
    assert_eq!(list_unauth["unavailableReason"], "gh_not_authenticated");
    let detail_msg = list_unauth["unavailableDetail"].as_str().unwrap();
    assert!(detail_msg.contains("[redacted-token]"), "{detail_msg}");
    assert!(!detail_msg.contains("ghp_secret"), "{detail_msg}");

    let logged = read_gh_log(&gh_log);
    assert!(
        logged
            .iter()
            .all(|entry| entry["args"] == json!(["auth", "status"])),
        "must never invoke gh auth login: {logged:?}"
    );
    stop(&mut child, &rpc).await;
}

#[tokio::test]
async fn reads_bounded_pr_list_detail_paged_diff_and_check_logs() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let primary_repo = root.join("primary-repo");
    let secondary_repo = root.join("secondary-repo");
    let head_oid = init_repo_on_branch(
        &primary_repo,
        "feat/pr-workspace",
        "https://github.com/acme/widgets.git",
    );
    let _secondary_head = init_repo_on_branch(
        &secondary_repo,
        "other-branch",
        "https://github.com/acme/secondary.git",
    );
    write_executable(&root.join("codex"), include_str!("fixtures/run-codex.py"));
    let gh_script = root.join("fake-gh");
    write_executable(&gh_script, FAKE_GH_SCRIPT);
    let gh_log = root.join("gh-log.jsonl");

    let (mut child, rpc) = launch_agentd(root, &gh_script, "1", &head_oid, &gh_log).await;
    call(
        &rpc,
        "project.add",
        json!({
            "workspacePath": primary_repo,
            "folders": [primary_repo, secondary_repo],
        }),
    )
    .await
    .unwrap();
    let session_id = call(
        &rpc,
        "session.create",
        json!({"agent":"codex","transport":"native","workspacePath":primary_repo,"model":"fixture"}),
    )
    .await
    .unwrap()["snapshot"]["sessionId"]
        .clone();

    // Omitting `repository` in a multi-repository project acts on the primary repository.
    let list = call(&rpc, "git.pr.list", json!({"sessionId": session_id}))
        .await
        .unwrap();
    assert_eq!(list["available"], true);
    assert_eq!(list["ghAvailable"], true);
    assert_eq!(list["ghAuthenticated"], true);
    assert_eq!(list["viewerLogin"], "lkq9873");
    assert_eq!(list["repoSlug"], "acme/widgets");
    assert_eq!(list["localBranch"], "feat/pr-workspace");
    assert_eq!(list["currentBranchPullRequest"], 42);
    assert_eq!(list["truncated"], false);

    let prs = list["pullRequests"].as_array().unwrap();
    assert_eq!(prs.len(), 2);
    assert_eq!(prs[0]["number"], 42);
    assert_eq!(prs[0]["isMine"], true);
    assert_eq!(prs[0]["reviewRequestedFromMe"], false);
    assert_eq!(prs[0]["matchesCurrentBranch"], true);
    assert_eq!(prs[0]["reviewDecision"], "changes_requested");

    assert_eq!(prs[1]["number"], 43);
    assert_eq!(prs[1]["isMine"], false);
    assert_eq!(prs[1]["reviewRequestedFromMe"], true);
    assert_eq!(prs[1]["matchesCurrentBranch"], false);

    // Explicit `repository` selects the attached secondary repository.
    let secondary_list = call(
        &rpc,
        "git.pr.list",
        json!({"sessionId": session_id, "repository": secondary_repo, "limit": 1}),
    )
    .await
    .unwrap();
    assert_eq!(
        PathBuf::from(secondary_list["repository"].as_str().unwrap()),
        secondary_repo
    );
    assert_eq!(secondary_list["repoSlug"], "acme/secondary");
    assert_eq!(secondary_list["truncated"], true);
    assert_eq!(secondary_list["pullRequests"].as_array().unwrap().len(), 1);

    // Detailed PR read model: files, comments, reviews, positioned review threads, checks & log tails.
    let detail_res = call(
        &rpc,
        "git.pr.get",
        json!({"sessionId": session_id, "number": 42}),
    )
    .await
    .unwrap();
    let pr = &detail_res["pullRequest"];
    assert_eq!(pr["identity"]["number"], 42);
    assert_eq!(pr["identity"]["headRefOid"], head_oid);
    assert_eq!(pr["freshness"]["headMatchesLocal"], true);
    assert_eq!(pr["files"].as_array().unwrap().len(), 2);
    assert_eq!(pr["comments"].as_array().unwrap().len(), 1);
    assert_eq!(pr["reviews"].as_array().unwrap().len(), 1);
    assert_eq!(pr["reviews"][0]["state"], "changes_requested");

    let threads = pr["reviewThreads"].as_array().unwrap();
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0]["id"], "501");
    assert_eq!(threads[0]["path"], "src/lib.rs");
    assert_eq!(threads[0]["line"], 12);
    assert_eq!(threads[0]["side"], "right");
    assert_eq!(threads[0]["comments"].as_array().unwrap().len(), 2);

    assert_eq!(pr["checksSummary"]["total"], 2);
    assert_eq!(pr["checksSummary"]["passed"], 1);
    assert_eq!(pr["checksSummary"]["failed"], 1);
    let checks = pr["checks"].as_array().unwrap();
    let failed_check = checks.iter().find(|c| c["name"] == "clippy").unwrap();
    assert_eq!(failed_check["status"], "failed");
    assert_eq!(failed_check["runId"], 9001);
    assert_eq!(failed_check["jobId"], 7001);
    assert_eq!(failed_check["canReadFailureLog"], true);
    let auto_tail = failed_check["failureLogTail"].as_str().unwrap();
    assert!(auto_tail.contains("unused variable `x`"));
    assert!(auto_tail.contains("[redacted-token]"));
    assert!(!auto_tail.contains("ghp_secret"));

    // Paged unified diff & single-file diff with parsed hunks.
    let file_diff = call(
        &rpc,
        "git.pr.diff",
        json!({"sessionId": session_id, "number": 42, "path": "src/lib.rs"}),
    )
    .await
    .unwrap();
    assert_eq!(file_diff["files"].as_array().unwrap().len(), 2);
    assert_eq!(file_diff["hasMore"], false);
    assert!(
        file_diff["patch"]
            .as_str()
            .unwrap()
            .contains("+    input + 1")
    );
    assert_eq!(file_diff["hunks"].as_array().unwrap().len(), 1);

    // Explicit check failure log tail endpoint.
    let check_log = call(
        &rpc,
        "git.pr.checkLog",
        json!({
            "sessionId": session_id,
            "number": 42,
            "checkId": "job-7001",
            "tailLines": 5,
        }),
    )
    .await
    .unwrap();
    assert_eq!(check_log["checkName"], "clippy");
    assert_eq!(check_log["jobId"], 7001);
    assert!(
        check_log["tail"]
            .as_str()
            .unwrap()
            .contains("could not compile `widgets`")
    );

    stop(&mut child, &rpc).await;
}

#[tokio::test]
async fn sends_pr_fix_follow_through_to_explicit_session_and_gates_remote_writes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let workspace = root.join("repo");
    let head_oid = init_repo_on_branch(
        &workspace,
        "feat/pr-workspace",
        "https://github.com/acme/widgets.git",
    );
    write_executable(&root.join("codex"), include_str!("fixtures/run-codex.py"));
    let gh_script = root.join("fake-gh");
    write_executable(&gh_script, FAKE_GH_SCRIPT);
    let gh_log = root.join("gh-log.jsonl");

    let (mut child, rpc) = launch_agentd(root, &gh_script, "1", &head_oid, &gh_log).await;
    let session_a = call(
        &rpc,
        "session.create",
        json!({"agent":"codex","transport":"native","workspacePath":workspace,"model":"fixture"}),
    )
    .await
    .unwrap()["snapshot"]["sessionId"]
        .clone();
    let session_b = call(
        &rpc,
        "session.create",
        json!({"agent":"codex","transport":"native","workspacePath":workspace,"model":"fixture"}),
    )
    .await
    .unwrap()["snapshot"]["sessionId"]
        .clone();
    assert_ne!(session_a, session_b);

    // 1. Stale head SHA is rejected for fix follow-through.
    let stale_fix_err = call(
        &rpc,
        "git.pr.sendFix",
        json!({
            "sessionId": session_b,
            "number": 42,
            "expectedHeadRefOid": "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef",
            "includeAllUnresolvedFeedback": true,
        }),
    )
    .await
    .unwrap_err();
    assert!(
        stale_fix_err.contains("head SHA changed"),
        "expected stale head error, got: {stale_fix_err}"
    );

    // 2. Preview and send fix follow-through to explicit `session_b`.
    let preview = call(
        &rpc,
        "git.pr.previewFix",
        json!({
            "sessionId": session_b,
            "number": 42,
            "expectedHeadRefOid": head_oid,
            "threadIds": ["501"],
            "reviewIds": ["PRR_kwDO1"],
            "failedCheckIds": ["job-7001"],
            "prompt": "Prioritize the overflow check in src/lib.rs.",
        }),
    )
    .await
    .unwrap();
    let composed_prompt = preview["prompt"].as_str().unwrap();
    assert!(composed_prompt.contains("src/lib.rs:12"));
    assert!(composed_prompt.contains("checked_add"));
    assert!(composed_prompt.contains("unused variable `x`"));
    assert!(composed_prompt.contains("Prioritize the overflow check"));

    let sent = call(
        &rpc,
        "git.pr.sendFix",
        json!({
            "sessionId": session_b,
            "number": 42,
            "expectedHeadRefOid": head_oid,
            "threadIds": ["501"],
            "reviewIds": ["PRR_kwDO1"],
            "failedCheckIds": ["job-7001"],
            "prompt": "Prioritize the overflow check in src/lib.rs.",
        }),
    )
    .await
    .unwrap();
    assert_eq!(sent["sessionId"], session_b);
    assert!(sent["turnId"].as_str().is_some_and(|id| !id.is_empty()));

    // Verify `session_a` still has 0 turns while `session_b` received the turn.
    let snap_a = call(&rpc, "session.snapshot", json!({"sessionId": session_a}))
        .await
        .unwrap();
    let snap_b = call(&rpc, "session.snapshot", json!({"sessionId": session_b}))
        .await
        .unwrap();
    assert_eq!(snap_a["turns"].as_array().unwrap().len(), 0);
    assert_eq!(snap_b["turns"].as_array().unwrap().len(), 1);

    // 3. Remote write actions require `confirmed: true` and matching `expectedHeadRefOid`.
    let unconfirmed_comment = call(
        &rpc,
        "git.pr.comment",
        json!({
            "sessionId": session_a,
            "number": 42,
            "expectedHeadRefOid": head_oid,
            "body": "Addressed in local branch.",
            "confirmed": false,
        }),
    )
    .await
    .unwrap_err();
    assert!(unconfirmed_comment.contains("confirmed: true"));

    let unconfirmed_review = call(
        &rpc,
        "git.pr.review",
        json!({
            "sessionId": session_a,
            "number": 42,
            "expectedHeadRefOid": head_oid,
            "event": "approve",
            "confirmed": false,
        }),
    )
    .await
    .unwrap_err();
    assert!(unconfirmed_review.contains("confirmed: true"));

    let unconfirmed_merge = call(
        &rpc,
        "git.pr.merge",
        json!({
            "sessionId": session_a,
            "number": 42,
            "expectedHeadRefOid": head_oid,
            "method": "squash",
            "confirmed": false,
        }),
    )
    .await
    .unwrap_err();
    assert!(unconfirmed_merge.contains("confirmed: true"));

    let stale_merge = call(
        &rpc,
        "git.pr.merge",
        json!({
            "sessionId": session_a,
            "number": 42,
            "expectedHeadRefOid": "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef",
            "method": "squash",
            "confirmed": true,
        }),
    )
    .await
    .unwrap_err();
    assert!(stale_merge.contains("head SHA changed"));

    // Confirmed write actions execute with head SHA verification.
    let comment_res = call(
        &rpc,
        "git.pr.comment",
        json!({
            "sessionId": session_a,
            "number": 42,
            "expectedHeadRefOid": head_oid,
            "body": "Updated compute() to use saturating_add.",
            "confirmed": true,
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        comment_res["url"],
        "https://github.com/acme/widgets/pull/42#issuecomment-999"
    );

    let review_res = call(
        &rpc,
        "git.pr.review",
        json!({
            "sessionId": session_a,
            "number": 42,
            "expectedHeadRefOid": head_oid,
            "event": "request_changes",
            "body": "Please add one more overflow test.",
            "confirmed": true,
        }),
    )
    .await
    .unwrap();
    assert_eq!(review_res["event"], "request_changes");

    let merge_res = call(
        &rpc,
        "git.pr.merge",
        json!({
            "sessionId": session_a,
            "number": 42,
            "expectedHeadRefOid": head_oid,
            "method": "squash",
            "subject": "feat: add bounded PR review workspace (#42)",
            "confirmed": true,
        }),
    )
    .await
    .unwrap();
    assert_eq!(merge_res["method"], "squash");
    assert_eq!(merge_res["headRefOid"], head_oid);

    let logged = read_gh_log(&gh_log);
    assert!(logged.iter().any(|entry| {
        entry["args"]
            == json!([
                "pr",
                "comment",
                "42",
                "--body",
                "Updated compute() to use saturating_add."
            ])
    }));
    assert!(logged.iter().any(|entry| {
        entry["args"]
            == json!([
                "pr",
                "review",
                "42",
                "--request-changes",
                "--body",
                "Please add one more overflow test."
            ])
    }));
    assert!(logged.iter().any(|entry| {
        entry["args"]
            == json!([
                "pr",
                "merge",
                "42",
                "--squash",
                "--match-head-commit",
                head_oid,
                "--subject",
                "feat: add bounded PR review workspace (#42)"
            ])
    }));

    stop(&mut child, &rpc).await;
}
