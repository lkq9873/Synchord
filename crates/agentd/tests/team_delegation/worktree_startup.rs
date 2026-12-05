//! C4: the team launcher must preserve the member's workspace and permission
//! choice through the native transport. Real trust behavior is measured by
//! `scripts/check-worktree-startup.py`; these stand-ins guard the routing.

use super::*;
use std::collections::HashSet;

async fn check_members(agent: &str, permission: &str) {
    let h = Harness::new().await;
    let work = h.workspace();
    repository(&work);
    // A lead can work below the repository root. Each member must start in
    // the corresponding subdirectory of its own worktree.
    let workspace = work.join("src");
    std::fs::create_dir(&workspace).unwrap();
    std::fs::write(workspace.join("module.txt"), "uncommitted source\n").unwrap();
    let member = json!({"agent": agent, "permissionMode": permission});
    let lead = h
        .rpc(
            "session.create",
            json!({"agent": "claude", "workspacePath": workspace, "transport": "native",
                   "team": {"enabled": true, "worktrees": true, "members": [member, member]}}),
        )
        .await["snapshot"]["sessionId"]
        .clone();
    let turn = h
        .start_turn(
            &lead,
            &delegate(json!([
                {"action": "start", "member": format!("{agent}-1"), "brief": "Check the first module."},
                {"action": "start", "member": format!("{agent}-2"), "brief": "Check the second module."},
                {"action": "wait", "mode": "all", "timeoutSeconds": 30}
            ])),
        )
        .await;
    h.completion(&lead, &turn).await;
    let results = h.results();
    assert_eq!(results.len(), 3, "{results:?}");
    assert!(results.iter().all(|(_, _, error)| !error), "{results:?}");
    let team = h
        .team_when(&lead, |team| {
            team["heads"].as_array().is_some_and(|heads| {
                heads.len() == 2
                    && heads
                        .iter()
                        .all(|head| head["status"] == "completed" && head["live"] == false)
            })
        })
        .await;
    for head in team["heads"].as_array().unwrap() {
        assert_eq!(head["permissionMode"], permission, "{head}");
    }

    let mut directories = HashSet::new();
    let mut record = |cwd: &Value| {
        let cwd = PathBuf::from(cwd.as_str().expect("native workspace"));
        assert!(
            cwd.starts_with(h.root.path().join("state/team-worktrees")),
            "{cwd:?}"
        );
        assert!(cwd.ends_with("src"), "{cwd:?}");
        assert!(
            directories.insert(cwd),
            "two members used the same workspace"
        );
    };
    match agent {
        "claude" => {
            for launch in h.lines("claude-argv.jsonl") {
                if launch["cwd"] == json!(workspace) {
                    continue; // The leader.
                }
                record(&launch["cwd"]);
                let args = launch["argv"].as_array().unwrap();
                assert!(
                    args.contains(&json!("-p")),
                    "head must use Claude's print/SDK route"
                );
                let mode = args
                    .iter()
                    .position(|arg| arg == "--permission-mode")
                    .unwrap();
                assert_eq!(args[mode + 1], permission);
                assert!(!args.contains(&json!("--dangerously-skip-permissions")));
            }
        }
        "codex" => {
            let threads = h.lines("codex-threads.jsonl");
            let turns = h.lines("codex-turns.jsonl");
            assert_eq!(turns.len(), 2);
            for thread in threads {
                let params = &thread["params"];
                record(&params["cwd"]);
                assert_eq!(params["runtimeWorkspaceRoots"], json!([params["cwd"]]));
                let turn = turns
                    .iter()
                    .find(|turn| turn["thread"] == thread["thread"])
                    .unwrap();
                assert_eq!(
                    turn["cwd"], params["cwd"],
                    "first prompt must stay in the member's worktree"
                );
                if permission == "read-only" {
                    assert_eq!(turn["approvalPolicy"], "on-request");
                    assert_eq!(turn["approvalsReviewer"], "user");
                    assert_eq!(turn["sandboxPolicy"]["type"], "workspaceWrite");
                } else {
                    assert_eq!(turn["approvalPolicy"], "never");
                    assert_eq!(turn["sandboxPolicy"]["type"], "dangerFullAccess");
                }
            }
        }
        "grok" => {
            let prompts = h.lines("grok-prompts.jsonl");
            let launches = h.lines("grok-argv.jsonl");
            for session in h.lines("grok-sessions.jsonl") {
                record(&session["cwd"]);
                let launch = launches
                    .iter()
                    .find(|launch| launch["pid"] == session["pid"])
                    .unwrap();
                let args = launch["argv"].as_array().unwrap();
                let agent = args
                    .iter()
                    .position(|arg| arg == &json!("agent"))
                    .expect("agent");
                assert_eq!(args.last(), Some(&json!("stdio")));
                assert_eq!(
                    args.contains(&json!("--always-approve")),
                    permission != "default"
                );
                match permission {
                    "default" => {
                        assert_eq!(agent, 0);
                        assert!(launch["sandbox"].is_null());
                    }
                    "always-approve-sandboxed" => {
                        assert_eq!(args[agent - 2], json!("--sandbox"));
                        assert_eq!(args[agent - 1], json!("workspace"));
                        assert_eq!(launch["sandbox"], json!("workspace"));
                    }
                    _ => {
                        assert_eq!(args[agent - 2], json!("--sandbox"));
                        assert_eq!(args[agent - 1], json!("off"));
                        assert_eq!(launch["sandbox"], json!("off"));
                    }
                }
                let own: Vec<_> = prompts
                    .iter()
                    .filter(|prompt| {
                        prompt["pid"] == session["pid"]
                            && prompt["sessionId"] == session["sessionId"]
                    })
                    .collect();
                let brief = if permission == "default" {
                    assert_eq!(own.len(), 2);
                    assert_eq!(own[0]["text"], "/always-approve off");
                    &own[1]["text"]
                } else {
                    assert_eq!(own.len(), 1);
                    &own[0]["text"]
                };
                assert!(brief.as_str().unwrap().starts_with("Check the "));
            }
        }
        _ => unreachable!(),
    }
    assert_eq!(directories.len(), 2);
    assert_eq!(text(&workspace.join("module.txt")), "uncommitted source\n");
    assert_eq!(
        text(&work.join("lead.txt")),
        "committed\nuncommitted by the lead\n"
    );
    h.stop().await;
}

#[tokio::test]
async fn claude_members_keep_their_worktrees_and_permission_modes() {
    for mode in ["default", "bypassPermissions"] {
        check_members("claude", mode).await;
    }
}

#[tokio::test]
async fn codex_members_keep_their_worktrees_and_permission_modes() {
    for mode in ["read-only", "agent-full-access"] {
        check_members("codex", mode).await;
    }
}

#[tokio::test]
async fn grok_members_keep_their_worktrees_and_permission_modes() {
    for mode in ["default", "always-approve", "always-approve-sandboxed"] {
        check_members("grok", mode).await;
    }
}
