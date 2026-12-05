//! Git operations explicitly reported by a command's native result.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitOperation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub commit: Option<GitCommitOperation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub push: Option<GitPushOperation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub branch: Option<GitBranchOperation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pull_request: Option<GitPullRequestOperation>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
pub struct GitCommitOperation {
    /// The reported full or abbreviated commit hash.
    pub sha: String,
    pub kind: GitCommitOperationKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub branch: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum GitCommitOperationKind {
    Committed,
    Amended,
    CherryPicked,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
pub struct GitPushOperation {
    pub branch: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
pub struct GitBranchOperation {
    pub r#ref: String,
    pub action: GitBranchOperationAction,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum GitBranchOperationAction {
    Merged,
    Rebased,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
pub struct GitPullRequestOperation {
    #[ts(type = "number")]
    pub number: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub url: Option<String>,
    pub action: GitPullRequestOperationAction,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum GitPullRequestOperationAction {
    Created,
    Edited,
    Merged,
    Commented,
    Closed,
    Reopened,
    Ready,
    Draft,
    AutoMergeEnabled,
    AutoMergeDisabled,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn command_metadata_is_additive_and_uses_owned_wire_names() {
        let old = json!({"type":"command","command":"git status"});
        let detail: crate::ToolDetail = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(serde_json::to_value(detail).unwrap(), old);
        let detail = json!({"type":"command","command":"git commit","gitOperation":{
            "commit":{"sha":"50b401c","kind":"cherry_picked"},
            "pullRequest":{"number":7,"action":"auto_merge_enabled"},
        }});
        let parsed: crate::ToolDetail = serde_json::from_value(detail.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), detail);
        assert_eq!(
            serde_json::to_value(GitOperation::default()).unwrap(),
            json!({})
        );
    }
}
