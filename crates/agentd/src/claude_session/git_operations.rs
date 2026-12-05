//! Claude Code's BashOutput.gitOperation (installed 2.1.289 tools schema).
//! Map native metadata only; command text/stdout never establish an operation.
use serde_json::Value;
use synchord_protocol::{
    GitBranchOperation, GitBranchOperationAction, GitCommitOperation, GitCommitOperationKind,
    GitOperation, GitPullRequestOperation, GitPullRequestOperationAction, GitPushOperation,
};

fn text(value: &Value, key: &str, max: usize) -> Option<String> {
    value
        .get(key)?
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= max && !s.chars().any(char::is_control))
        .map(str::to_owned)
}

fn commit(value: &Value) -> Option<GitCommitOperation> {
    let sha = text(value, "sha", 64)?;
    if sha.len() < 4 || !sha.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let kind = match value.get("kind")?.as_str()? {
        "committed" => GitCommitOperationKind::Committed,
        "amended" => GitCommitOperationKind::Amended,
        "cherry-picked" => GitCommitOperationKind::CherryPicked,
        _ => return None,
    };
    Some(GitCommitOperation {
        sha,
        kind,
        branch: text(value, "branch", 1024),
    })
}

fn branch(value: &Value) -> Option<GitBranchOperation> {
    let action = match value.get("action")?.as_str()? {
        "merged" => GitBranchOperationAction::Merged,
        "rebased" => GitBranchOperationAction::Rebased,
        _ => return None,
    };
    Some(GitBranchOperation {
        r#ref: text(value, "ref", 1024)?,
        action,
    })
}

fn pull_request(value: &Value) -> Option<GitPullRequestOperation> {
    let number = value
        .get("number")?
        .as_u64()
        .filter(|n| (1..=9_007_199_254_740_991).contains(n))?;
    let action = match value.get("action")?.as_str()? {
        "created" => GitPullRequestOperationAction::Created,
        "edited" => GitPullRequestOperationAction::Edited,
        "merged" => GitPullRequestOperationAction::Merged,
        "commented" => GitPullRequestOperationAction::Commented,
        "closed" => GitPullRequestOperationAction::Closed,
        "reopened" => GitPullRequestOperationAction::Reopened,
        "ready" => GitPullRequestOperationAction::Ready,
        "draft" => GitPullRequestOperationAction::Draft,
        "auto-merge-enabled" => GitPullRequestOperationAction::AutoMergeEnabled,
        "auto-merge-disabled" => GitPullRequestOperationAction::AutoMergeDisabled,
        _ => return None,
    };
    let url = text(value, "url", 2048).and_then(|url| {
        let mut url = reqwest::Url::parse(&url).ok()?;
        if !matches!(url.scheme(), "http" | "https")
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return None;
        }
        url.set_query(None);
        url.set_fragment(None);
        Some(url.into())
    });
    Some(GitPullRequestOperation {
        number,
        url,
        action,
    })
}

pub(super) fn read(reported: Option<&Value>) -> Option<GitOperation> {
    let value = reported?.get("gitOperation")?;
    let operation = GitOperation {
        commit: value.get("commit").and_then(commit),
        push: value.get("push").and_then(|v| {
            Some(GitPushOperation {
                branch: text(v, "branch", 1024)?,
            })
        }),
        branch: value.get("branch").and_then(branch),
        pull_request: value.get("pr").and_then(pull_request),
    };
    (operation != GitOperation::default()).then_some(operation)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn reported_actions_map_without_interpreting_command_output() {
        for (native, own) in [
            ("committed", "committed"),
            ("amended", "amended"),
            ("cherry-picked", "cherry_picked"),
        ] {
            let reported =
                json!({"gitOperation":{"commit":{"sha":"50b401c","kind":native,"branch":"probe"}}});
            let wire = serde_json::to_value(read(Some(&reported)).unwrap()).unwrap();
            assert_eq!(wire["commit"]["kind"], own);
            assert_eq!(wire["commit"]["sha"], "50b401c");
        }
        for native in [
            "created",
            "edited",
            "merged",
            "commented",
            "closed",
            "reopened",
            "ready",
            "draft",
            "auto-merge-enabled",
            "auto-merge-disabled",
        ] {
            let reported = json!({"gitOperation":{"pr":{"number":7,"url":"https://github.com/example/repo/pull/7","action":native}}});
            let wire = serde_json::to_value(read(Some(&reported)).unwrap()).unwrap();
            assert_eq!(wire["pullRequest"]["action"], native.replace('-', "_"));
        }
        assert!(
            read(Some(
                &json!({"stdout":"[main 50b401c] committed\n","stderr":""})
            ))
            .is_none()
        );
    }
    #[test]
    fn unknown_and_invalid_parts_do_not_erase_valid_native_operations() {
        let value = json!({"gitOperation":{
            "commit":{"sha":"not a commit","kind":"committed"},
            "push":{"branch":"feature"},
            "branch":{"ref":"main","action":"future"},
            "pr":{"number":7,"action":"created","url":"javascript:alert(1)"},
        }});
        let operation = read(Some(&value)).unwrap();
        assert!(operation.commit.is_none() && operation.branch.is_none());
        assert_eq!(operation.push.unwrap().branch, "feature");
        assert!(operation.pull_request.unwrap().url.is_none());
        let value = json!({"gitOperation":{"pr":{"number":7,"action":"created","url":"https://github.com/example/repo/pull/7?token=discard#fragment"}}});
        assert_eq!(
            read(Some(&value))
                .unwrap()
                .pull_request
                .unwrap()
                .url
                .as_deref(),
            Some("https://github.com/example/repo/pull/7")
        );
        for value in [
            json!({"commit":{"sha":"50b401c","kind":"unknown"}}),
            json!({"pr":{"number":0,"action":"created"}}),
            json!({"push":{"branch":"x\ny"}}),
        ] {
            assert!(read(Some(&json!({"gitOperation":value}))).is_none());
        }
    }
}
