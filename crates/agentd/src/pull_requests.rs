use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use synchord_protocol::{
    AgentPath, CommentPullRequestParams, CommentPullRequestResponse, GetPullRequestParams,
    GetPullRequestResponse, GitDiffLayer, GitPullRequestUnavailableReason, ListPullRequestsParams,
    ListPullRequestsResponse, MergePullRequestParams, MergePullRequestResponse,
    PreviewPullRequestFixResponse, PullRequestCheck, PullRequestCheckKind, PullRequestCheckStatus,
    PullRequestChecksSummary, PullRequestComment, PullRequestCommentSide, PullRequestDetail,
    PullRequestDiffFileSummary, PullRequestFile, PullRequestFreshness, PullRequestIdentity,
    PullRequestMergeMethod, PullRequestReview, PullRequestReviewComment, PullRequestReviewDecision,
    PullRequestReviewEvent, PullRequestReviewState, PullRequestReviewThread, PullRequestState,
    PullRequestSummary, ReadPullRequestCheckLogParams, ReadPullRequestCheckLogResponse,
    ReadPullRequestDiffParams, ReadPullRequestDiffResponse, RelPath, ReviewPullRequestParams,
    ReviewPullRequestResponse, SendPullRequestFixParams, SendPullRequestFixResponse, TurnId,
};

use crate::git::{
    GIT_TIMEOUT, check_gh_auth, current_head, gh_command_error, gh_executable, list_remotes,
    parse_diff_hunks, read_branch_upstream, redact_secrets, resolve_session_repositories,
    run_gh_with_timeout, select_session_repository, status, validate_remote_name,
};

const DEFAULT_PR_LIST_LIMIT: u32 = 30;
const MAX_PR_LIST_LIMIT: u32 = 100;
const MAX_PR_FILES: usize = 200;
const MAX_PR_COMMENTS: usize = 100;
const MAX_PR_REVIEWS: usize = 100;
const MAX_PR_REVIEW_THREADS: usize = 100;
const MAX_PR_THREAD_COMMENTS: usize = 50;
const MAX_PR_CHECKS: usize = 100;
const MAX_AUTO_FAILURE_LOGS: usize = 3;

const MAX_PR_BODY_BYTES: usize = 64 * 1024;
const MAX_PR_COMMENT_BODY_BYTES: usize = 16 * 1024;
const MAX_PR_DIFF_HUNK_BYTES: usize = 8 * 1024;

const MAX_PR_RAW_DIFF_BYTES: usize = 4 * 1024 * 1024;
const DEFAULT_PR_DIFF_PAGE_BYTES: u32 = 128 * 1024;
const MIN_PR_DIFF_PAGE_BYTES: u32 = 1024;
const MAX_PR_DIFF_PAGE_BYTES: u32 = 512 * 1024;

const DEFAULT_INLINE_CHECK_LOG_BYTES: u32 = 8 * 1024;
const DEFAULT_INLINE_CHECK_LOG_LINES: u32 = 80;
const DEFAULT_CHECK_LOG_TAIL_BYTES: u32 = 32 * 1024;
const MIN_CHECK_LOG_TAIL_BYTES: u32 = 512;
const MAX_CHECK_LOG_TAIL_BYTES: u32 = 128 * 1024;
const DEFAULT_CHECK_LOG_TAIL_LINES: u32 = 200;
const MIN_CHECK_LOG_TAIL_LINES: u32 = 5;
const MAX_CHECK_LOG_TAIL_LINES: u32 = 1000;

const MAX_WRITE_BODY_BYTES: usize = 65_536;
const MAX_WRITE_SUBJECT_BYTES: usize = 512;

#[derive(Debug)]
pub(crate) enum PrError {
    InvalidParams(String),
    StaleHead(String),
    Runtime(String),
}

impl PrError {
    pub(crate) fn invalid_params(message: impl Into<String>) -> Self {
        Self::InvalidParams(message.into())
    }

    pub(crate) fn stale_head(message: impl Into<String>) -> Self {
        Self::StaleHead(message.into())
    }

    pub(crate) fn runtime(message: impl Into<String>) -> Self {
        Self::Runtime(message.into())
    }
}

impl fmt::Display for PrError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidParams(message) | Self::StaleHead(message) | Self::Runtime(message) => {
                formatter.write_str(message)
            }
        }
    }
}

impl std::error::Error for PrError {}

#[derive(Clone, Debug)]
struct ResolvedPrRepository {
    repository: AgentPath,
    workspace_root: PathBuf,
    is_repository: bool,
    local_branch: Option<String>,
    local_head_oid: Option<String>,
    selected_remote: Option<String>,
    repo_slug: Option<String>,
}

async fn resolve_pr_repository(
    primary_workspace: &AgentPath,
    extra_folders: &[String],
    requested_repository: Option<&AgentPath>,
    requested_remote: Option<&str>,
) -> Result<ResolvedPrRepository, PrError> {
    let resolved = resolve_session_repositories(primary_workspace, extra_folders).await;
    let selected = select_session_repository(&resolved, requested_repository)
        .map_err(|error| PrError::invalid_params(error.to_string()))?;
    let workspace_root = PathBuf::from(selected.repository.as_str());
    let repo_status = status(workspace_root.clone())
        .await
        .map_err(|error| PrError::runtime(error.to_string()))?;
    if !repo_status.repository {
        return Ok(ResolvedPrRepository {
            repository: selected.repository.clone(),
            workspace_root,
            is_repository: false,
            local_branch: None,
            local_head_oid: None,
            selected_remote: None,
            repo_slug: None,
        });
    }
    let local_head_oid = current_head(&workspace_root)
        .await
        .ok()
        .or_else(|| repo_status.head.clone());
    let remotes = list_remotes(&workspace_root)
        .await
        .map_err(|error| PrError::runtime(error.to_string()))?;
    if let Some(requested) = requested_remote {
        let validated = validate_remote_name(requested)
            .map_err(|error| PrError::invalid_params(error.to_string()))?;
        if !remotes.iter().any(|remote| remote.name == validated) {
            return Err(PrError::invalid_params(format!(
                "remote {validated} is not configured in this repository"
            )));
        }
    }
    let upstream = match repo_status.branch.as_deref() {
        Some(branch) => read_branch_upstream(&workspace_root, branch, &remotes)
            .await
            .map_err(|error| PrError::runtime(error.to_string()))?,
        None => None,
    };
    let selected_remote = if let Some(requested) = requested_remote {
        Some(
            validate_remote_name(requested)
                .map_err(|error| PrError::invalid_params(error.to_string()))?
                .to_owned(),
        )
    } else if let Some(upstream) = &upstream
        && remotes.iter().any(|remote| remote.name == upstream.remote)
    {
        Some(upstream.remote.clone())
    } else if remotes.iter().any(|remote| remote.name == "origin") {
        Some("origin".to_owned())
    } else {
        remotes.first().map(|remote| remote.name.clone())
    };
    let repo_slug = selected_remote
        .as_deref()
        .and_then(|name| remotes.iter().find(|remote| remote.name == name))
        .and_then(|remote| {
            remote
                .fetch_url
                .as_deref()
                .and_then(parse_github_repo_slug)
                .or_else(|| remote.push_url.as_deref().and_then(parse_github_repo_slug))
        });
    Ok(ResolvedPrRepository {
        repository: selected.repository.clone(),
        workspace_root,
        is_repository: true,
        local_branch: repo_status.branch,
        local_head_oid,
        selected_remote,
        repo_slug,
    })
}

fn parse_github_repo_slug(url: &str) -> Option<String> {
    let trimmed = url.trim().trim_end_matches('/');
    let path = trimmed
        .strip_prefix("https://github.com/")
        .or_else(|| trimmed.strip_prefix("http://github.com/"))
        .or_else(|| trimmed.strip_prefix("ssh://git@github.com/"))
        .or_else(|| trimmed.strip_prefix("git@github.com:"))?;
    let path = path.strip_suffix(".git").unwrap_or(path);
    let mut parts = path.split('/');
    let owner = parts.next()?.trim();
    let repo = parts.next()?.trim();
    if parts.next().is_some() || owner.is_empty() || repo.is_empty() {
        return None;
    }
    if !owner
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
        || !repo
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
    {
        return None;
    }
    Some(format!("{owner}/{repo}"))
}

fn parse_viewer_login_from_auth_status(text: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some((_, after_account)) = trimmed.split_once("Logged in to ") {
            let candidate = if let Some((_, rest)) = after_account.split_once(" account ") {
                rest.split_whitespace().next()
            } else if let Some((_, rest)) = after_account.split_once(" as ") {
                rest.split_whitespace().next()
            } else {
                None
            };
            if let Some(raw) = candidate {
                let login = raw.trim_matches(|ch: char| {
                    matches!(ch, '(' | ')' | ',' | ';' | ':' | '\'' | '"')
                });
                if !login.is_empty()
                    && login
                        .chars()
                        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
                {
                    return Some(login.to_owned());
                }
            }
        }
    }
    None
}

async fn detect_viewer_login(workspace_root: &Path, gh: &OsString) -> Option<String> {
    if let Ok(output) =
        run_gh_with_timeout(gh, workspace_root, &["auth", "status"], GIT_TIMEOUT).await
        && output.status.success()
    {
        let stdout = String::from_utf8_lossy(&output.stdout);
        if let Some(login) = parse_viewer_login_from_auth_status(&stdout) {
            return Some(login);
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        if let Some(login) = parse_viewer_login_from_auth_status(&stderr) {
            return Some(login);
        }
    }
    #[derive(Deserialize)]
    struct GhUser {
        login: String,
    }
    let output = run_gh_with_timeout(
        gh,
        workspace_root,
        &["api", "--method", "GET", "user"],
        GIT_TIMEOUT,
    )
    .await
    .ok()?;
    if !output.status.success() {
        return None;
    }
    let parsed: GhUser = serde_json::from_slice(&output.stdout).ok()?;
    let login = parsed.login.trim().to_owned();
    (!login.is_empty()).then_some(login)
}

async fn require_authenticated_gh(workspace_root: &Path, gh: &OsString) -> Result<(), PrError> {
    let auth = check_gh_auth(workspace_root, gh).await;
    if !auth.gh_available {
        return Err(PrError::runtime(auth.detail.unwrap_or_else(|| {
            "GitHub CLI (gh) is not installed on this host".to_owned()
        })));
    }
    if !auth.gh_authenticated {
        return Err(PrError::runtime(
            auth.detail
                .unwrap_or_else(|| "GitHub CLI (gh) is not signed in".to_owned()),
        ));
    }
    Ok(())
}

fn require_ready_repository(resolved: &ResolvedPrRepository) -> Result<&str, PrError> {
    if !resolved.is_repository {
        return Err(PrError::invalid_params(
            "workspace is not inside a Git repository",
        ));
    }
    resolved
        .selected_remote
        .as_deref()
        .ok_or_else(|| PrError::invalid_params("no Git remote is configured for this repository"))
}

pub(crate) async fn session_list_pull_requests(
    primary_workspace: AgentPath,
    extra_folders: Vec<String>,
    params: ListPullRequestsParams,
) -> Result<ListPullRequestsResponse, PrError> {
    list_pull_requests_with_gh(primary_workspace, extra_folders, params, gh_executable()).await
}

pub(crate) async fn list_pull_requests_with_gh(
    primary_workspace: AgentPath,
    extra_folders: Vec<String>,
    params: ListPullRequestsParams,
    gh: OsString,
) -> Result<ListPullRequestsResponse, PrError> {
    let resolved = resolve_pr_repository(
        &primary_workspace,
        &extra_folders,
        params.repository.as_ref(),
        params.remote.as_deref(),
    )
    .await?;
    if !resolved.is_repository {
        return Ok(ListPullRequestsResponse {
            repository: resolved.repository,
            remote: None,
            repo_slug: None,
            local_branch: None,
            local_head_oid: None,
            available: false,
            gh_available: false,
            gh_authenticated: false,
            viewer_login: None,
            unavailable_reason: Some(GitPullRequestUnavailableReason::NotARepository),
            unavailable_detail: Some("Workspace is not inside a Git repository".to_owned()),
            current_branch_pull_request: None,
            pull_requests: Vec::new(),
            truncated: false,
        });
    }
    if resolved.selected_remote.is_none() {
        return Ok(ListPullRequestsResponse {
            repository: resolved.repository,
            remote: None,
            repo_slug: None,
            local_branch: resolved.local_branch,
            local_head_oid: resolved.local_head_oid,
            available: false,
            gh_available: false,
            gh_authenticated: false,
            viewer_login: None,
            unavailable_reason: Some(GitPullRequestUnavailableReason::NoRemote),
            unavailable_detail: Some("No Git remote is configured for this repository".to_owned()),
            current_branch_pull_request: None,
            pull_requests: Vec::new(),
            truncated: false,
        });
    }
    let auth = check_gh_auth(&resolved.workspace_root, &gh).await;
    if !auth.gh_available || !auth.gh_authenticated {
        return Ok(ListPullRequestsResponse {
            repository: resolved.repository,
            remote: resolved.selected_remote,
            repo_slug: resolved.repo_slug,
            local_branch: resolved.local_branch,
            local_head_oid: resolved.local_head_oid,
            available: false,
            gh_available: auth.gh_available,
            gh_authenticated: auth.gh_authenticated,
            viewer_login: None,
            unavailable_reason: auth.reason,
            unavailable_detail: auth.detail,
            current_branch_pull_request: None,
            pull_requests: Vec::new(),
            truncated: false,
        });
    }
    let viewer_login = detect_viewer_login(&resolved.workspace_root, &gh).await;
    let limit = params
        .limit
        .unwrap_or(DEFAULT_PR_LIST_LIMIT)
        .clamp(1, MAX_PR_LIST_LIMIT);
    let fetch_limit = (limit + 1).to_string();
    let args = [
        "pr",
        "list",
        "--state",
        "open",
        "--limit",
        &fetch_limit,
        "--json",
        "number,title,state,isDraft,url,author,baseRefName,headRefName,headRefOid,createdAt,updatedAt,additions,deletions,changedFiles,reviewDecision,reviewRequests",
    ];
    let output = run_gh_with_timeout(&gh, &resolved.workspace_root, &args, GIT_TIMEOUT)
        .await
        .map_err(|error| PrError::runtime(format!("failed to run gh pr list: {error}")))?;
    if !output.status.success() {
        return Err(PrError::runtime(
            gh_command_error("gh pr list", &output).to_string(),
        ));
    }
    let raw_items: Vec<GhPrListItem> = serde_json::from_slice(&output.stdout)
        .map_err(|error| PrError::runtime(format!("gh pr list returned invalid JSON: {error}")))?;
    let truncated = raw_items.len() > limit as usize;
    let pull_requests = raw_items
        .into_iter()
        .take(limit as usize)
        .map(|item| {
            into_pull_request_summary(
                item,
                viewer_login.as_deref(),
                resolved.local_branch.as_deref(),
            )
        })
        .collect::<Vec<_>>();
    let current_branch_pull_request = pull_requests
        .iter()
        .find(|pr| pr.matches_current_branch)
        .map(|pr| pr.number);
    Ok(ListPullRequestsResponse {
        repository: resolved.repository,
        remote: resolved.selected_remote,
        repo_slug: resolved.repo_slug,
        local_branch: resolved.local_branch,
        local_head_oid: resolved.local_head_oid,
        available: true,
        gh_available: true,
        gh_authenticated: true,
        viewer_login,
        unavailable_reason: None,
        unavailable_detail: None,
        current_branch_pull_request,
        pull_requests,
        truncated,
    })
}

pub(crate) async fn session_get_pull_request(
    primary_workspace: AgentPath,
    extra_folders: Vec<String>,
    params: GetPullRequestParams,
) -> Result<GetPullRequestResponse, PrError> {
    get_pull_request_with_gh(primary_workspace, extra_folders, params, gh_executable()).await
}

pub(crate) async fn get_pull_request_with_gh(
    primary_workspace: AgentPath,
    extra_folders: Vec<String>,
    params: GetPullRequestParams,
    gh: OsString,
) -> Result<GetPullRequestResponse, PrError> {
    if params.number == 0 {
        return Err(PrError::invalid_params(
            "pull request number must be a positive integer",
        ));
    }
    let resolved = resolve_pr_repository(
        &primary_workspace,
        &extra_folders,
        params.repository.as_ref(),
        params.remote.as_deref(),
    )
    .await?;
    let remote = require_ready_repository(&resolved)?.to_owned();
    require_authenticated_gh(&resolved.workspace_root, &gh).await?;
    let viewer_login = detect_viewer_login(&resolved.workspace_root, &gh).await;
    let number_str = params.number.to_string();
    let view_args = [
        "pr",
        "view",
        &number_str,
        "--json",
        "number,title,body,state,isDraft,url,author,baseRefName,headRefName,headRefOid,createdAt,updatedAt,mergedAt,closedAt,mergeable,mergeStateStatus,reviewDecision,reviewRequests,additions,deletions,changedFiles,files,comments,reviews,statusCheckRollup",
    ];
    let view_output = run_gh_with_timeout(&gh, &resolved.workspace_root, &view_args, GIT_TIMEOUT)
        .await
        .map_err(|error| PrError::runtime(format!("failed to run gh pr view: {error}")))?;
    if !view_output.status.success() {
        return Err(PrError::runtime(
            gh_command_error("gh pr view", &view_output).to_string(),
        ));
    }
    let raw_detail: GhPrViewItem = serde_json::from_slice(&view_output.stdout)
        .map_err(|error| PrError::runtime(format!("gh pr view returned invalid JSON: {error}")))?;

    let repo_slug = resolved
        .repo_slug
        .clone()
        .or_else(|| parse_github_repo_slug_from_pr_url(&raw_detail.url));
    let (review_threads, review_threads_truncated) = fetch_review_threads(
        &resolved.workspace_root,
        &gh,
        repo_slug.as_deref(),
        params.number,
    )
    .await?;

    let mut pull_request = build_pull_request_detail(
        &resolved,
        &remote,
        repo_slug.clone(),
        viewer_login.as_deref(),
        raw_detail,
        review_threads,
        review_threads_truncated,
    );

    let mut auto_logs_fetched = 0usize;
    for check in &mut pull_request.checks {
        if auto_logs_fetched >= MAX_AUTO_FAILURE_LOGS {
            break;
        }
        if check.can_read_failure_log
            && let Some(job_id) = check.job_id
            && let Ok((tail, _, truncated)) = fetch_check_failure_log_tail(
                &resolved.workspace_root,
                &gh,
                repo_slug.as_deref(),
                check.run_id,
                job_id,
                DEFAULT_INLINE_CHECK_LOG_BYTES,
                DEFAULT_INLINE_CHECK_LOG_LINES,
            )
            .await
            && !tail.is_empty()
        {
            check.failure_log_tail = Some(tail);
            check.failure_log_truncated = truncated;
            auto_logs_fetched += 1;
        }
    }

    Ok(GetPullRequestResponse {
        repository: resolved.repository,
        remote,
        pull_request,
    })
}

pub(crate) async fn session_read_pull_request_diff(
    primary_workspace: AgentPath,
    extra_folders: Vec<String>,
    params: ReadPullRequestDiffParams,
) -> Result<ReadPullRequestDiffResponse, PrError> {
    read_pull_request_diff_with_gh(primary_workspace, extra_folders, params, gh_executable()).await
}

pub(crate) async fn read_pull_request_diff_with_gh(
    primary_workspace: AgentPath,
    extra_folders: Vec<String>,
    params: ReadPullRequestDiffParams,
    gh: OsString,
) -> Result<ReadPullRequestDiffResponse, PrError> {
    if params.number == 0 {
        return Err(PrError::invalid_params(
            "pull request number must be a positive integer",
        ));
    }
    let resolved = resolve_pr_repository(
        &primary_workspace,
        &extra_folders,
        params.repository.as_ref(),
        params.remote.as_deref(),
    )
    .await?;
    let remote = require_ready_repository(&resolved)?.to_owned();
    require_authenticated_gh(&resolved.workspace_root, &gh).await?;
    let meta = fetch_pr_head_meta(&resolved.workspace_root, &gh, params.number).await?;
    let number_str = params.number.to_string();
    let diff_args = ["pr", "diff", &number_str, "--color", "never"];
    let diff_output = run_gh_with_timeout(&gh, &resolved.workspace_root, &diff_args, GIT_TIMEOUT)
        .await
        .map_err(|error| PrError::runtime(format!("failed to run gh pr diff: {error}")))?;
    if !diff_output.status.success() {
        return Err(PrError::runtime(
            gh_command_error("gh pr diff", &diff_output).to_string(),
        ));
    }
    let (raw_diff, source_truncated) =
        truncate_utf8_bytes(&diff_output.stdout, MAX_PR_RAW_DIFF_BYTES);
    let sections = split_unified_diff_sections(&raw_diff);
    let files = sections
        .iter()
        .map(|section| PullRequestDiffFileSummary {
            path: section.path.clone(),
            old_path: section.old_path.clone(),
            byte_offset: section.byte_offset as u64,
            byte_len: section.patch.len() as u64,
            hunk_count: section.hunk_count,
        })
        .collect::<Vec<_>>();

    let selected_source = if let Some(target_path) = &params.path {
        sections
            .iter()
            .find(|section| {
                section.path == *target_path || section.old_path.as_ref() == Some(target_path)
            })
            .map(|section| section.patch.as_str())
            .unwrap_or("")
    } else {
        raw_diff.as_str()
    };

    let page_budget = params
        .max_bytes
        .unwrap_or(DEFAULT_PR_DIFF_PAGE_BYTES)
        .clamp(MIN_PR_DIFF_PAGE_BYTES, MAX_PR_DIFF_PAGE_BYTES) as usize;
    let total_bytes = selected_source.len() as u64;
    let requested_offset = params.offset_bytes.unwrap_or(0) as usize;
    let (patch, actual_offset, next_offset_bytes, has_more) =
        slice_utf8_page(selected_source, requested_offset, page_budget);
    let hunks = if actual_offset == 0 && !has_more {
        parse_diff_hunks(&patch, GitDiffLayer::Unstaged)
    } else {
        Vec::new()
    };

    Ok(ReadPullRequestDiffResponse {
        repository: resolved.repository,
        remote,
        number: params.number,
        head_ref_oid: meta.head_ref_oid,
        updated_at: meta.updated_at,
        path: params.path,
        files,
        patch,
        hunks,
        offset_bytes: actual_offset as u64,
        total_bytes,
        next_offset_bytes: next_offset_bytes.map(|value| value as u64),
        has_more,
        source_truncated,
    })
}

pub(crate) async fn session_read_pull_request_check_log(
    primary_workspace: AgentPath,
    extra_folders: Vec<String>,
    params: ReadPullRequestCheckLogParams,
) -> Result<ReadPullRequestCheckLogResponse, PrError> {
    read_pull_request_check_log_with_gh(primary_workspace, extra_folders, params, gh_executable())
        .await
}

pub(crate) async fn read_pull_request_check_log_with_gh(
    primary_workspace: AgentPath,
    extra_folders: Vec<String>,
    params: ReadPullRequestCheckLogParams,
    gh: OsString,
) -> Result<ReadPullRequestCheckLogResponse, PrError> {
    if params.number == 0 {
        return Err(PrError::invalid_params(
            "pull request number must be a positive integer",
        ));
    }
    let check_id = params.check_id.trim();
    if check_id.is_empty() || check_id.len() > 256 {
        return Err(PrError::invalid_params("checkId must not be empty"));
    }
    let resolved = resolve_pr_repository(
        &primary_workspace,
        &extra_folders,
        params.repository.as_ref(),
        params.remote.as_deref(),
    )
    .await?;
    let remote = require_ready_repository(&resolved)?.to_owned();
    require_authenticated_gh(&resolved.workspace_root, &gh).await?;
    let number_str = params.number.to_string();
    let view_args = [
        "pr",
        "view",
        &number_str,
        "--json",
        "number,url,statusCheckRollup",
    ];
    let output = run_gh_with_timeout(&gh, &resolved.workspace_root, &view_args, GIT_TIMEOUT)
        .await
        .map_err(|error| PrError::runtime(format!("failed to run gh pr view: {error}")))?;
    if !output.status.success() {
        return Err(PrError::runtime(
            gh_command_error("gh pr view", &output).to_string(),
        ));
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct RollupEnvelope {
        #[serde(default)]
        url: String,
        #[serde(default)]
        status_check_rollup: Vec<serde_json::Value>,
    }
    let envelope: RollupEnvelope = serde_json::from_slice(&output.stdout)
        .map_err(|error| PrError::runtime(format!("gh pr view returned invalid JSON: {error}")))?;
    let (checks, _, _) = parse_status_checks(&envelope.status_check_rollup);
    let check = checks
        .into_iter()
        .find(|item| {
            item.id == check_id
                || item.job_id.is_some_and(|job| job.to_string() == check_id)
                || item.name == check_id
        })
        .ok_or_else(|| {
            PrError::invalid_params(format!(
                "check {check_id} was not found on pull request #{}",
                params.number
            ))
        })?;
    let job_id = check.job_id.ok_or_else(|| {
        PrError::invalid_params(format!(
            "check {} does not expose a GitHub Actions job id for log retrieval",
            check.name
        ))
    })?;
    let repo_slug = resolved
        .repo_slug
        .clone()
        .or_else(|| parse_github_repo_slug_from_pr_url(&envelope.url));
    let max_bytes = params
        .tail_bytes
        .unwrap_or(DEFAULT_CHECK_LOG_TAIL_BYTES)
        .clamp(MIN_CHECK_LOG_TAIL_BYTES, MAX_CHECK_LOG_TAIL_BYTES);
    let max_lines = params
        .tail_lines
        .unwrap_or(DEFAULT_CHECK_LOG_TAIL_LINES)
        .clamp(MIN_CHECK_LOG_TAIL_LINES, MAX_CHECK_LOG_TAIL_LINES);
    let (tail, total_bytes, truncated) = fetch_check_failure_log_tail(
        &resolved.workspace_root,
        &gh,
        repo_slug.as_deref(),
        check.run_id,
        job_id,
        max_bytes,
        max_lines,
    )
    .await?;

    Ok(ReadPullRequestCheckLogResponse {
        repository: resolved.repository,
        remote,
        number: params.number,
        check_id: check.id,
        check_name: check.name,
        run_id: check.run_id,
        job_id: Some(job_id),
        tail,
        total_bytes,
        truncated,
    })
}

pub(crate) async fn session_preview_pull_request_fix(
    primary_workspace: AgentPath,
    extra_folders: Vec<String>,
    params: SendPullRequestFixParams,
) -> Result<PreviewPullRequestFixResponse, PrError> {
    preview_pull_request_fix_with_gh(primary_workspace, extra_folders, params, gh_executable())
        .await
}

pub(crate) async fn preview_pull_request_fix_with_gh(
    primary_workspace: AgentPath,
    extra_folders: Vec<String>,
    params: SendPullRequestFixParams,
    gh: OsString,
) -> Result<PreviewPullRequestFixResponse, PrError> {
    let expected_oid = validate_expected_head_oid(&params.expected_head_ref_oid)?;
    let detail_response = get_pull_request_with_gh(
        primary_workspace,
        extra_folders,
        GetPullRequestParams {
            session_id: params.session_id.clone(),
            repository: params.repository.clone(),
            remote: params.remote.clone(),
            number: params.number,
        },
        gh,
    )
    .await?;
    let detail = &detail_response.pull_request;
    if detail.identity.head_ref_oid != expected_oid {
        return Err(PrError::stale_head(format!(
            "Pull request #{} head SHA changed from {} to {}; refresh the pull request before sending fixes",
            params.number, expected_oid, detail.identity.head_ref_oid
        )));
    }
    let prompt = compose_pull_request_fix_prompt(detail, &params)?;
    Ok(PreviewPullRequestFixResponse {
        repository: detail_response.repository,
        remote: detail_response.remote,
        number: params.number,
        head_ref_oid: detail.identity.head_ref_oid.clone(),
        updated_at: detail.updated_at.clone(),
        session_id: params.session_id,
        prompt,
    })
}

pub(crate) fn build_send_pull_request_fix_response(
    preview: PreviewPullRequestFixResponse,
    turn_id: TurnId,
) -> SendPullRequestFixResponse {
    SendPullRequestFixResponse {
        repository: preview.repository,
        remote: preview.remote,
        number: preview.number,
        head_ref_oid: preview.head_ref_oid,
        updated_at: preview.updated_at,
        session_id: preview.session_id,
        turn_id,
        prompt: preview.prompt,
    }
}

pub(crate) async fn session_comment_pull_request(
    primary_workspace: AgentPath,
    extra_folders: Vec<String>,
    params: CommentPullRequestParams,
) -> Result<CommentPullRequestResponse, PrError> {
    comment_pull_request_with_gh(primary_workspace, extra_folders, params, gh_executable()).await
}

pub(crate) async fn comment_pull_request_with_gh(
    primary_workspace: AgentPath,
    extra_folders: Vec<String>,
    params: CommentPullRequestParams,
    gh: OsString,
) -> Result<CommentPullRequestResponse, PrError> {
    if !params.confirmed {
        return Err(PrError::invalid_params(
            "posting a GitHub pull request comment requires explicit confirmation (confirmed: true)",
        ));
    }
    if params.number == 0 {
        return Err(PrError::invalid_params(
            "pull request number must be a positive integer",
        ));
    }
    let expected_oid = validate_expected_head_oid(&params.expected_head_ref_oid)?;
    let body = validate_write_body(&params.body, "comment body")?;
    let resolved = resolve_pr_repository(
        &primary_workspace,
        &extra_folders,
        params.repository.as_ref(),
        params.remote.as_deref(),
    )
    .await?;
    let remote = require_ready_repository(&resolved)?.to_owned();
    require_authenticated_gh(&resolved.workspace_root, &gh).await?;
    let meta =
        verify_pull_request_head_oid(&resolved.workspace_root, &gh, params.number, expected_oid)
            .await?;
    let number_str = params.number.to_string();
    let args = ["pr", "comment", &number_str, "--body", &body];
    let output = run_gh_with_timeout(&gh, &resolved.workspace_root, &args, GIT_TIMEOUT)
        .await
        .map_err(|error| PrError::runtime(format!("failed to run gh pr comment: {error}")))?;
    if !output.status.success() {
        return Err(PrError::runtime(
            gh_command_error("gh pr comment", &output).to_string(),
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let url = stdout
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| line.starts_with("https://") || line.starts_with("http://"))
        .map(str::to_owned);
    let summary = format!("Posted comment on pull request #{}", params.number);
    Ok(CommentPullRequestResponse {
        repository: resolved.repository,
        remote,
        number: params.number,
        head_ref_oid: meta.head_ref_oid,
        url,
        summary,
    })
}

pub(crate) async fn session_review_pull_request(
    primary_workspace: AgentPath,
    extra_folders: Vec<String>,
    params: ReviewPullRequestParams,
) -> Result<ReviewPullRequestResponse, PrError> {
    review_pull_request_with_gh(primary_workspace, extra_folders, params, gh_executable()).await
}

pub(crate) async fn review_pull_request_with_gh(
    primary_workspace: AgentPath,
    extra_folders: Vec<String>,
    params: ReviewPullRequestParams,
    gh: OsString,
) -> Result<ReviewPullRequestResponse, PrError> {
    if !params.confirmed {
        return Err(PrError::invalid_params(
            "submitting a GitHub pull request review requires explicit confirmation (confirmed: true)",
        ));
    }
    if params.number == 0 {
        return Err(PrError::invalid_params(
            "pull request number must be a positive integer",
        ));
    }
    let expected_oid = validate_expected_head_oid(&params.expected_head_ref_oid)?;
    let body = match params.body.as_deref() {
        Some(raw) if !raw.trim().is_empty() => Some(validate_write_body(raw, "review body")?),
        _ => None,
    };
    if matches!(
        params.event,
        PullRequestReviewEvent::RequestChanges | PullRequestReviewEvent::Comment
    ) && body.is_none()
    {
        return Err(PrError::invalid_params(
            "request_changes and comment reviews require a non-empty review body",
        ));
    }
    let resolved = resolve_pr_repository(
        &primary_workspace,
        &extra_folders,
        params.repository.as_ref(),
        params.remote.as_deref(),
    )
    .await?;
    let remote = require_ready_repository(&resolved)?.to_owned();
    require_authenticated_gh(&resolved.workspace_root, &gh).await?;
    let meta =
        verify_pull_request_head_oid(&resolved.workspace_root, &gh, params.number, expected_oid)
            .await?;
    let number_str = params.number.to_string();
    let event_flag = match params.event {
        PullRequestReviewEvent::Approve => "--approve",
        PullRequestReviewEvent::RequestChanges => "--request-changes",
        PullRequestReviewEvent::Comment => "--comment",
    };
    let mut args = vec!["pr", "review", &number_str, event_flag];
    if let Some(body_ref) = body.as_deref() {
        args.push("--body");
        args.push(body_ref);
    }
    let output = run_gh_with_timeout(&gh, &resolved.workspace_root, &args, GIT_TIMEOUT)
        .await
        .map_err(|error| PrError::runtime(format!("failed to run gh pr review: {error}")))?;
    if !output.status.success() {
        return Err(PrError::runtime(
            gh_command_error("gh pr review", &output).to_string(),
        ));
    }
    let action_label = match params.event {
        PullRequestReviewEvent::Approve => "Approved",
        PullRequestReviewEvent::RequestChanges => "Requested changes on",
        PullRequestReviewEvent::Comment => "Reviewed",
    };
    let summary = format!("{action_label} pull request #{}", params.number);
    Ok(ReviewPullRequestResponse {
        repository: resolved.repository,
        remote,
        number: params.number,
        head_ref_oid: meta.head_ref_oid,
        event: params.event,
        summary,
    })
}

pub(crate) async fn session_merge_pull_request(
    primary_workspace: AgentPath,
    extra_folders: Vec<String>,
    params: MergePullRequestParams,
) -> Result<MergePullRequestResponse, PrError> {
    merge_pull_request_with_gh(primary_workspace, extra_folders, params, gh_executable()).await
}

pub(crate) async fn merge_pull_request_with_gh(
    primary_workspace: AgentPath,
    extra_folders: Vec<String>,
    params: MergePullRequestParams,
    gh: OsString,
) -> Result<MergePullRequestResponse, PrError> {
    if !params.confirmed {
        return Err(PrError::invalid_params(
            "merging a GitHub pull request requires explicit confirmation (confirmed: true)",
        ));
    }
    if params.number == 0 {
        return Err(PrError::invalid_params(
            "pull request number must be a positive integer",
        ));
    }
    let expected_oid = validate_expected_head_oid(&params.expected_head_ref_oid)?;
    let subject = match params.subject.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            let trimmed = raw.trim();
            if trimmed.len() > MAX_WRITE_SUBJECT_BYTES || trimmed.contains('\0') {
                return Err(PrError::invalid_params(
                    "merge subject must contain 1–512 safe characters",
                ));
            }
            Some(trimmed.to_owned())
        }
        _ => None,
    };
    let body = match params.body.as_deref() {
        Some(raw) if !raw.trim().is_empty() => Some(validate_write_body(raw, "merge body")?),
        _ => None,
    };
    let resolved = resolve_pr_repository(
        &primary_workspace,
        &extra_folders,
        params.repository.as_ref(),
        params.remote.as_deref(),
    )
    .await?;
    let remote = require_ready_repository(&resolved)?.to_owned();
    require_authenticated_gh(&resolved.workspace_root, &gh).await?;
    let meta =
        verify_pull_request_head_oid(&resolved.workspace_root, &gh, params.number, expected_oid)
            .await?;
    let number_str = params.number.to_string();
    let method_flag = match params.method {
        PullRequestMergeMethod::Merge => "--merge",
        PullRequestMergeMethod::Squash => "--squash",
        PullRequestMergeMethod::Rebase => "--rebase",
    };
    let mut args = vec![
        "pr",
        "merge",
        &number_str,
        method_flag,
        "--match-head-commit",
        expected_oid,
    ];
    if let Some(subject_ref) = subject.as_deref() {
        args.push("--subject");
        args.push(subject_ref);
    }
    if let Some(body_ref) = body.as_deref() {
        args.push("--body");
        args.push(body_ref);
    }
    let output = run_gh_with_timeout(&gh, &resolved.workspace_root, &args, GIT_TIMEOUT)
        .await
        .map_err(|error| PrError::runtime(format!("failed to run gh pr merge: {error}")))?;
    if !output.status.success() {
        return Err(PrError::runtime(
            gh_command_error("gh pr merge", &output).to_string(),
        ));
    }
    let method_label = match params.method {
        PullRequestMergeMethod::Merge => "merge commit",
        PullRequestMergeMethod::Squash => "squash and merge",
        PullRequestMergeMethod::Rebase => "rebase and merge",
    };
    let summary = format!(
        "Merged pull request #{} ({}) at head {}",
        params.number, method_label, meta.head_ref_oid
    );
    Ok(MergePullRequestResponse {
        repository: resolved.repository,
        remote,
        number: params.number,
        head_ref_oid: meta.head_ref_oid,
        method: params.method,
        summary,
    })
}

fn validate_expected_head_oid(raw: &str) -> Result<&str, PrError> {
    let trimmed = raw.trim();
    if trimmed.len() < 7 || trimmed.len() > 64 || !trimmed.chars().all(|ch| ch.is_ascii_hexdigit())
    {
        return Err(PrError::invalid_params(
            "expectedHeadRefOid must be a valid Git commit SHA",
        ));
    }
    Ok(trimmed)
}

fn validate_write_body(raw: &str, label: &str) -> Result<String, PrError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(PrError::invalid_params(format!(
            "{label} must not be empty"
        )));
    }
    if raw.len() > MAX_WRITE_BODY_BYTES || raw.contains('\0') {
        return Err(PrError::invalid_params(format!(
            "{label} must contain at most 64 KiB of safe text"
        )));
    }
    Ok(raw.to_owned())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhPrHeadMeta {
    pub head_ref_oid: String,
    pub updated_at: String,
}

async fn fetch_pr_head_meta(
    workspace_root: &Path,
    gh: &OsString,
    number: u64,
) -> Result<GhPrHeadMeta, PrError> {
    let number_str = number.to_string();
    let args = ["pr", "view", &number_str, "--json", "headRefOid,updatedAt"];
    let output = run_gh_with_timeout(gh, workspace_root, &args, GIT_TIMEOUT)
        .await
        .map_err(|error| PrError::runtime(format!("failed to run gh pr view: {error}")))?;
    if !output.status.success() {
        return Err(PrError::runtime(
            gh_command_error("gh pr view", &output).to_string(),
        ));
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|error| PrError::runtime(format!("gh pr view returned invalid JSON: {error}")))
}

async fn verify_pull_request_head_oid(
    workspace_root: &Path,
    gh: &OsString,
    number: u64,
    expected_oid: &str,
) -> Result<GhPrHeadMeta, PrError> {
    let meta = fetch_pr_head_meta(workspace_root, gh, number).await?;
    if meta.head_ref_oid != expected_oid {
        return Err(PrError::stale_head(format!(
            "Pull request #{number} head SHA changed from {expected_oid} to {}; refresh the pull request before continuing",
            meta.head_ref_oid
        )));
    }
    Ok(meta)
}

fn parse_github_repo_slug_from_pr_url(url: &str) -> Option<String> {
    let trimmed = url.trim();
    let rest = trimmed
        .strip_prefix("https://github.com/")
        .or_else(|| trimmed.strip_prefix("http://github.com/"))?;
    let mut parts = rest.split('/');
    let owner = parts.next()?.trim();
    let repo = parts.next()?.trim();
    let pull_segment = parts.next()?;
    if pull_segment != "pull" && pull_segment != "pulls" {
        return None;
    }
    if owner.is_empty() || repo.is_empty() {
        return None;
    }
    Some(format!("{owner}/{repo}"))
}

#[derive(Deserialize)]
struct GhActor {
    #[serde(default)]
    login: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    slug: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhPrListItem {
    number: u64,
    #[serde(default)]
    title: String,
    #[serde(default)]
    state: String,
    #[serde(default)]
    is_draft: bool,
    #[serde(default)]
    url: String,
    #[serde(default)]
    author: Option<GhActor>,
    #[serde(default)]
    base_ref_name: String,
    #[serde(default)]
    head_ref_name: String,
    #[serde(default)]
    head_ref_oid: String,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    updated_at: String,
    #[serde(default)]
    additions: u64,
    #[serde(default)]
    deletions: u64,
    #[serde(default)]
    changed_files: u64,
    #[serde(default)]
    review_decision: Option<String>,
    #[serde(default)]
    review_requests: Vec<GhActor>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhPrFileItem {
    path: String,
    #[serde(default)]
    additions: u64,
    #[serde(default)]
    deletions: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhPrCommentItem {
    #[serde(default)]
    id: String,
    #[serde(default)]
    author: Option<GhActor>,
    #[serde(default)]
    author_association: Option<String>,
    #[serde(default)]
    body: String,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    url: Option<String>,
}

#[derive(Deserialize)]
struct GhCommitRef {
    #[serde(default)]
    oid: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhPrReviewItem {
    #[serde(default)]
    id: String,
    #[serde(default)]
    author: Option<GhActor>,
    #[serde(default)]
    author_association: Option<String>,
    #[serde(default)]
    state: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    submitted_at: Option<String>,
    #[serde(default)]
    commit: Option<GhCommitRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhPrViewItem {
    number: u64,
    #[serde(default)]
    title: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    state: String,
    #[serde(default)]
    is_draft: bool,
    #[serde(default)]
    url: String,
    #[serde(default)]
    author: Option<GhActor>,
    #[serde(default)]
    base_ref_name: String,
    #[serde(default)]
    head_ref_name: String,
    #[serde(default)]
    head_ref_oid: String,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    updated_at: String,
    #[serde(default)]
    merged_at: Option<String>,
    #[serde(default)]
    closed_at: Option<String>,
    #[serde(default)]
    mergeable: Option<String>,
    #[serde(default)]
    merge_state_status: Option<String>,
    #[serde(default)]
    review_decision: Option<String>,
    #[serde(default)]
    review_requests: Vec<GhActor>,
    #[serde(default)]
    additions: u64,
    #[serde(default)]
    deletions: u64,
    #[serde(default)]
    changed_files: u64,
    #[serde(default)]
    files: Vec<GhPrFileItem>,
    #[serde(default)]
    comments: Vec<GhPrCommentItem>,
    #[serde(default)]
    reviews: Vec<GhPrReviewItem>,
    #[serde(default)]
    status_check_rollup: Vec<serde_json::Value>,
}

fn parse_pr_state(raw: &str) -> PullRequestState {
    match raw.trim().to_ascii_uppercase().as_str() {
        "MERGED" => PullRequestState::Merged,
        "CLOSED" => PullRequestState::Closed,
        _ => PullRequestState::Open,
    }
}

fn parse_review_decision(raw: Option<&str>) -> PullRequestReviewDecision {
    match raw.unwrap_or("").trim().to_ascii_uppercase().as_str() {
        "APPROVED" => PullRequestReviewDecision::Approved,
        "CHANGES_REQUESTED" => PullRequestReviewDecision::ChangesRequested,
        "REVIEW_REQUIRED" => PullRequestReviewDecision::ReviewRequired,
        _ => PullRequestReviewDecision::None,
    }
}

fn parse_review_state(raw: &str) -> PullRequestReviewState {
    match raw.trim().to_ascii_uppercase().as_str() {
        "APPROVED" => PullRequestReviewState::Approved,
        "CHANGES_REQUESTED" => PullRequestReviewState::ChangesRequested,
        "COMMENTED" => PullRequestReviewState::Commented,
        "DISMISSED" => PullRequestReviewState::Dismissed,
        "PENDING" => PullRequestReviewState::Pending,
        _ => PullRequestReviewState::Other,
    }
}

fn extract_requested_reviewers(actors: &[GhActor]) -> Vec<String> {
    let mut reviewers = Vec::new();
    for actor in actors {
        let candidate = if !actor.login.trim().is_empty() {
            Some(actor.login.trim())
        } else if let Some(slug) = actor.slug.as_deref()
            && !slug.trim().is_empty()
        {
            Some(slug.trim())
        } else if let Some(name) = actor.name.as_deref()
            && !name.trim().is_empty()
        {
            Some(name.trim())
        } else {
            None
        };
        if let Some(value) = candidate
            && !reviewers.iter().any(|existing: &String| existing == value)
        {
            reviewers.push(value.to_owned());
        }
    }
    reviewers
}

fn into_pull_request_summary(
    item: GhPrListItem,
    viewer_login: Option<&str>,
    local_branch: Option<&str>,
) -> PullRequestSummary {
    let (author_login, author_name) = match item.author {
        Some(author) => (
            if author.login.trim().is_empty() {
                "unknown".to_owned()
            } else {
                author.login.trim().to_owned()
            },
            author.name.filter(|name| !name.trim().is_empty()),
        ),
        None => ("unknown".to_owned(), None),
    };
    let requested_reviewers = extract_requested_reviewers(&item.review_requests);
    let is_mine = viewer_login.is_some_and(|viewer| viewer.eq_ignore_ascii_case(&author_login));
    let review_requested_from_me = viewer_login.is_some_and(|viewer| {
        requested_reviewers
            .iter()
            .any(|reviewer| reviewer.eq_ignore_ascii_case(viewer))
    });
    let matches_current_branch = local_branch.is_some_and(|branch| branch == item.head_ref_name);
    PullRequestSummary {
        number: item.number,
        title: item.title,
        state: parse_pr_state(&item.state),
        is_draft: item.is_draft,
        url: item.url,
        author_login,
        author_name,
        base_ref_name: item.base_ref_name,
        head_ref_name: item.head_ref_name,
        head_ref_oid: item.head_ref_oid,
        created_at: item.created_at,
        updated_at: item.updated_at,
        additions: item.additions,
        deletions: item.deletions,
        changed_files: item.changed_files,
        review_decision: parse_review_decision(item.review_decision.as_deref()),
        requested_reviewers,
        is_mine,
        review_requested_from_me,
        matches_current_branch,
    }
}

#[allow(clippy::too_many_arguments)]
fn build_pull_request_detail(
    resolved: &ResolvedPrRepository,
    remote: &str,
    repo_slug: Option<String>,
    viewer_login: Option<&str>,
    raw: GhPrViewItem,
    review_threads: Vec<PullRequestReviewThread>,
    review_threads_truncated: bool,
) -> PullRequestDetail {
    let (author_login, author_name) = match raw.author {
        Some(author) => (
            if author.login.trim().is_empty() {
                "unknown".to_owned()
            } else {
                author.login.trim().to_owned()
            },
            author.name.filter(|name| !name.trim().is_empty()),
        ),
        None => ("unknown".to_owned(), None),
    };
    let requested_reviewers = extract_requested_reviewers(&raw.review_requests);
    let is_mine = viewer_login.is_some_and(|viewer| viewer.eq_ignore_ascii_case(&author_login));
    let review_requested_from_me = viewer_login.is_some_and(|viewer| {
        requested_reviewers
            .iter()
            .any(|reviewer| reviewer.eq_ignore_ascii_case(viewer))
    });
    let (body, body_truncated) = truncate_utf8_str(&raw.body, MAX_PR_BODY_BYTES);

    let mut files = Vec::new();
    let mut files_truncated = false;
    for file in raw.files {
        let Ok(path) = RelPath::new(file.path) else {
            continue;
        };
        if files.len() >= MAX_PR_FILES {
            files_truncated = true;
            break;
        }
        files.push(PullRequestFile {
            path,
            additions: file.additions,
            deletions: file.deletions,
        });
    }

    let comments_truncated = raw.comments.len() > MAX_PR_COMMENTS;
    let comments = raw
        .comments
        .into_iter()
        .take(MAX_PR_COMMENTS)
        .enumerate()
        .map(|(index, comment)| {
            let (comment_body, comment_truncated) =
                truncate_utf8_str(&comment.body, MAX_PR_COMMENT_BODY_BYTES);
            let login = comment
                .author
                .map(|actor| actor.login)
                .filter(|login| !login.trim().is_empty())
                .unwrap_or_else(|| "unknown".to_owned());
            let id = if comment.id.trim().is_empty() {
                format!("comment-{}", index + 1)
            } else {
                comment.id
            };
            PullRequestComment {
                id,
                author_login: login,
                author_association: comment
                    .author_association
                    .filter(|assoc| !assoc.trim().is_empty()),
                body: comment_body,
                body_truncated: comment_truncated,
                created_at: comment.created_at,
                url: comment.url.filter(|url| !url.trim().is_empty()),
            }
        })
        .collect::<Vec<_>>();

    let reviews_truncated = raw.reviews.len() > MAX_PR_REVIEWS;
    let reviews = raw
        .reviews
        .into_iter()
        .take(MAX_PR_REVIEWS)
        .enumerate()
        .map(|(index, review)| {
            let (review_body, review_truncated) =
                truncate_utf8_str(&review.body, MAX_PR_COMMENT_BODY_BYTES);
            let login = review
                .author
                .map(|actor| actor.login)
                .filter(|login| !login.trim().is_empty())
                .unwrap_or_else(|| "unknown".to_owned());
            let id = if review.id.trim().is_empty() {
                format!("review-{}", index + 1)
            } else {
                review.id
            };
            PullRequestReview {
                id,
                author_login: login,
                author_association: review
                    .author_association
                    .filter(|assoc| !assoc.trim().is_empty()),
                state: parse_review_state(&review.state),
                raw_state: review.state,
                body: review_body,
                body_truncated: review_truncated,
                submitted_at: review.submitted_at.filter(|value| !value.trim().is_empty()),
                commit_oid: review
                    .commit
                    .map(|commit| commit.oid)
                    .filter(|oid| !oid.trim().is_empty()),
            }
        })
        .collect::<Vec<_>>();

    let (checks, checks_summary, checks_truncated) = parse_status_checks(&raw.status_check_rollup);

    let head_matches_local = resolved.local_head_oid.as_deref().is_some_and(|local| {
        local == raw.head_ref_oid
            || raw.head_ref_oid.starts_with(local)
            || local.starts_with(&raw.head_ref_oid)
    });
    let identity = PullRequestIdentity {
        repository: resolved.repository.clone(),
        remote: remote.to_owned(),
        repo_slug,
        number: raw.number,
        url: raw.url,
        base_ref_name: raw.base_ref_name.clone(),
        head_ref_name: raw.head_ref_name.clone(),
        head_ref_oid: raw.head_ref_oid.clone(),
        updated_at: raw.updated_at.clone(),
    };
    let freshness = PullRequestFreshness {
        head_ref_oid: raw.head_ref_oid,
        updated_at: raw.updated_at.clone(),
        base_ref_name: raw.base_ref_name,
        head_ref_name: raw.head_ref_name,
        local_branch: resolved.local_branch.clone(),
        local_head_oid: resolved.local_head_oid.clone(),
        head_matches_local,
    };

    PullRequestDetail {
        identity,
        freshness,
        title: raw.title,
        body,
        body_truncated,
        state: parse_pr_state(&raw.state),
        is_draft: raw.is_draft,
        author_login,
        author_name,
        created_at: raw.created_at,
        updated_at: raw.updated_at,
        merged_at: raw.merged_at.filter(|value| !value.trim().is_empty()),
        closed_at: raw.closed_at.filter(|value| !value.trim().is_empty()),
        mergeable: raw.mergeable.filter(|value| !value.trim().is_empty()),
        merge_state_status: raw
            .merge_state_status
            .filter(|value| !value.trim().is_empty()),
        review_decision: parse_review_decision(raw.review_decision.as_deref()),
        requested_reviewers,
        is_mine,
        review_requested_from_me,
        additions: raw.additions,
        deletions: raw.deletions,
        changed_files: raw.changed_files,
        files,
        files_truncated,
        comments,
        comments_truncated,
        reviews,
        reviews_truncated,
        review_threads,
        review_threads_truncated,
        checks_summary,
        checks,
        checks_truncated,
    }
}

fn json_id_to_string(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(text) if !text.trim().is_empty() => Some(text.trim().to_owned()),
        serde_json::Value::Number(num) => Some(num.to_string()),
        _ => None,
    }
}

#[derive(Deserialize)]
struct RawRestReviewComment {
    #[serde(default)]
    id: serde_json::Value,
    #[serde(default)]
    pull_request_review_id: serde_json::Value,
    #[serde(default)]
    in_reply_to_id: serde_json::Value,
    #[serde(default)]
    path: String,
    #[serde(default)]
    diff_hunk: String,
    #[serde(default)]
    line: Option<u32>,
    #[serde(default)]
    start_line: Option<u32>,
    #[serde(default)]
    original_line: Option<u32>,
    #[serde(default)]
    original_start_line: Option<u32>,
    #[serde(default)]
    side: Option<String>,
    #[serde(default)]
    start_side: Option<String>,
    #[serde(default)]
    outdated: Option<bool>,
    #[serde(default)]
    user: Option<GhActor>,
    #[serde(default)]
    author: Option<GhActor>,
    #[serde(default)]
    body: String,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    updated_at: Option<String>,
    #[serde(default)]
    commit_id: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
}

fn parse_comment_side(raw: Option<&str>) -> Option<PullRequestCommentSide> {
    match raw?.trim().to_ascii_uppercase().as_str() {
        "LEFT" => Some(PullRequestCommentSide::Left),
        "RIGHT" => Some(PullRequestCommentSide::Right),
        _ => None,
    }
}

async fn fetch_review_threads(
    workspace_root: &Path,
    gh: &OsString,
    repo_slug: Option<&str>,
    number: u64,
) -> Result<(Vec<PullRequestReviewThread>, bool), PrError> {
    let endpoint = match repo_slug {
        Some(slug) => format!("repos/{slug}/pulls/{number}/comments?per_page=100"),
        None => format!("repos/{{owner}}/{{repo}}/pulls/{number}/comments?per_page=100"),
    };
    let args = ["api", "--method", "GET", &endpoint];
    let output = run_gh_with_timeout(gh, workspace_root, &args, GIT_TIMEOUT)
        .await
        .map_err(|error| {
            PrError::runtime(format!("failed to run gh api pulls/comments: {error}"))
        })?;
    if !output.status.success() {
        return Err(PrError::runtime(
            gh_command_error("gh api pulls/comments", &output).to_string(),
        ));
    }
    let raw_comments: Vec<RawRestReviewComment> =
        serde_json::from_slice(&output.stdout).map_err(|error| {
            PrError::runtime(format!(
                "gh api pulls/comments returned invalid JSON: {error}"
            ))
        })?;
    Ok(group_review_threads(raw_comments))
}

fn group_review_threads(
    raw_comments: Vec<RawRestReviewComment>,
) -> (Vec<PullRequestReviewThread>, bool) {
    struct ThreadBuilder {
        id: String,
        path: RelPath,
        side: PullRequestCommentSide,
        start_side: Option<PullRequestCommentSide>,
        line: Option<u32>,
        start_line: Option<u32>,
        original_line: Option<u32>,
        original_start_line: Option<u32>,
        outdated: bool,
        diff_hunk: String,
        diff_hunk_truncated: bool,
        comments: Vec<PullRequestReviewComment>,
        comments_truncated: bool,
    }

    let mut thread_order = Vec::new();
    let mut threads_by_root: BTreeMap<String, ThreadBuilder> = BTreeMap::new();
    let mut comment_to_root: BTreeMap<String, String> = BTreeMap::new();
    let mut threads_truncated = false;

    for (index, item) in raw_comments.into_iter().enumerate() {
        let comment_id = json_id_to_string(&item.id).unwrap_or_else(|| format!("rc-{}", index + 1));
        let review_id = json_id_to_string(&item.pull_request_review_id);
        let in_reply_to_id = json_id_to_string(&item.in_reply_to_id);
        let author_login = item
            .user
            .or(item.author)
            .map(|actor| actor.login)
            .filter(|login| !login.trim().is_empty())
            .unwrap_or_else(|| "unknown".to_owned());
        let (body, body_truncated) = truncate_utf8_str(&item.body, MAX_PR_COMMENT_BODY_BYTES);
        let comment = PullRequestReviewComment {
            id: comment_id.clone(),
            review_id,
            in_reply_to_id: in_reply_to_id.clone(),
            author_login,
            body,
            body_truncated,
            created_at: item.created_at,
            updated_at: item.updated_at.filter(|value| !value.trim().is_empty()),
            commit_oid: item.commit_id.filter(|value| !value.trim().is_empty()),
            url: item.html_url.filter(|value| !value.trim().is_empty()),
        };

        if let Some(parent_id) = &in_reply_to_id
            && let Some(root_id) = comment_to_root.get(parent_id).cloned().or_else(|| {
                threads_by_root
                    .contains_key(parent_id)
                    .then(|| parent_id.clone())
            })
            && let Some(thread) = threads_by_root.get_mut(&root_id)
        {
            comment_to_root.insert(comment_id, root_id);
            if thread.comments.len() < MAX_PR_THREAD_COMMENTS {
                thread.comments.push(comment);
            } else {
                thread.comments_truncated = true;
            }
            continue;
        }

        let Ok(path) = RelPath::new(item.path) else {
            continue;
        };
        if thread_order.len() >= MAX_PR_REVIEW_THREADS {
            threads_truncated = true;
            continue;
        }
        let side =
            parse_comment_side(item.side.as_deref()).unwrap_or(PullRequestCommentSide::Right);
        let start_side = parse_comment_side(item.start_side.as_deref());
        let outdated = item
            .outdated
            .unwrap_or_else(|| item.line.is_none() && item.original_line.is_some());
        let (diff_hunk, diff_hunk_truncated) =
            truncate_utf8_str(&item.diff_hunk, MAX_PR_DIFF_HUNK_BYTES);
        comment_to_root.insert(comment_id.clone(), comment_id.clone());
        thread_order.push(comment_id.clone());
        threads_by_root.insert(
            comment_id.clone(),
            ThreadBuilder {
                id: comment_id,
                path,
                side,
                start_side,
                line: item.line,
                start_line: item.start_line,
                original_line: item.original_line,
                original_start_line: item.original_start_line,
                outdated,
                diff_hunk,
                diff_hunk_truncated,
                comments: vec![comment],
                comments_truncated: false,
            },
        );
    }

    let threads = thread_order
        .into_iter()
        .filter_map(|id| threads_by_root.remove(&id))
        .map(|builder| PullRequestReviewThread {
            id: builder.id,
            path: builder.path,
            side: builder.side,
            start_side: builder.start_side,
            line: builder.line,
            start_line: builder.start_line,
            original_line: builder.original_line,
            original_start_line: builder.original_start_line,
            outdated: builder.outdated,
            diff_hunk: builder.diff_hunk,
            diff_hunk_truncated: builder.diff_hunk_truncated,
            comments: builder.comments,
            comments_truncated: builder.comments_truncated,
        })
        .collect();
    (threads, threads_truncated)
}

fn parse_status_checks(
    rollup: &[serde_json::Value],
) -> (Vec<PullRequestCheck>, PullRequestChecksSummary, bool) {
    let mut checks = Vec::new();
    let mut summary = PullRequestChecksSummary::default();
    let mut truncated = false;

    for (index, item) in rollup.iter().enumerate() {
        let typename = item
            .get("__typename")
            .and_then(|value| value.as_str())
            .unwrap_or("CheckRun");
        let kind = if typename == "StatusContext" {
            PullRequestCheckKind::StatusContext
        } else {
            PullRequestCheckKind::CheckRun
        };
        let name = item
            .get("name")
            .or_else(|| item.get("context"))
            .and_then(|value| value.as_str())
            .filter(|value| !value.trim().is_empty())
            .unwrap_or("check")
            .trim()
            .to_owned();
        let workflow_name = item
            .get("workflowName")
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        let raw_status = item
            .get("status")
            .or_else(|| item.get("state"))
            .and_then(|value| value.as_str())
            .unwrap_or("PENDING")
            .trim()
            .to_owned();
        let conclusion = item
            .get("conclusion")
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        let status = classify_check_status(kind, &raw_status, conclusion.as_deref());

        summary.total = summary.total.saturating_add(1);
        match status {
            PullRequestCheckStatus::Passed | PullRequestCheckStatus::Neutral => {
                summary.passed = summary.passed.saturating_add(1);
            }
            PullRequestCheckStatus::Failed
            | PullRequestCheckStatus::TimedOut
            | PullRequestCheckStatus::Cancelled
            | PullRequestCheckStatus::ActionRequired => {
                summary.failed = summary.failed.saturating_add(1);
            }
            PullRequestCheckStatus::Skipped => {
                summary.skipped = summary.skipped.saturating_add(1);
            }
            PullRequestCheckStatus::Queued
            | PullRequestCheckStatus::InProgress
            | PullRequestCheckStatus::Pending => {
                summary.pending = summary.pending.saturating_add(1);
            }
        }

        if checks.len() >= MAX_PR_CHECKS {
            truncated = true;
            continue;
        }

        let details_url = item
            .get("detailsUrl")
            .or_else(|| item.get("targetUrl"))
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        let (run_id, job_id) = details_url
            .as_deref()
            .map(parse_actions_run_and_job_ids)
            .unwrap_or((None, None));
        let id = item
            .get("id")
            .and_then(json_id_to_string)
            .or_else(|| job_id.map(|job| format!("job-{job}")))
            .unwrap_or_else(|| format!("check-{}", index + 1));
        let started_at = item
            .get("startedAt")
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        let completed_at = item
            .get("completedAt")
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        let can_read_failure_log = is_failed_check_status(status) && job_id.is_some();

        checks.push(PullRequestCheck {
            id,
            name,
            workflow_name,
            kind,
            status,
            raw_status,
            conclusion,
            started_at,
            completed_at,
            details_url,
            run_id,
            job_id,
            can_read_failure_log,
            failure_log_tail: None,
            failure_log_truncated: false,
        });
    }

    (checks, summary, truncated)
}

fn classify_check_status(
    kind: PullRequestCheckKind,
    raw_status: &str,
    conclusion: Option<&str>,
) -> PullRequestCheckStatus {
    if kind == PullRequestCheckKind::StatusContext {
        return match raw_status.trim().to_ascii_uppercase().as_str() {
            "SUCCESS" => PullRequestCheckStatus::Passed,
            "FAILURE" | "ERROR" => PullRequestCheckStatus::Failed,
            _ => PullRequestCheckStatus::Pending,
        };
    }
    match raw_status.trim().to_ascii_uppercase().as_str() {
        "QUEUED" | "WAITING" | "REQUESTED" => return PullRequestCheckStatus::Queued,
        "IN_PROGRESS" => return PullRequestCheckStatus::InProgress,
        "PENDING" => return PullRequestCheckStatus::Pending,
        _ => {}
    }
    match conclusion
        .unwrap_or("")
        .trim()
        .to_ascii_uppercase()
        .as_str()
    {
        "SUCCESS" => PullRequestCheckStatus::Passed,
        "FAILURE" | "STARTUP_FAILURE" | "STALE" => PullRequestCheckStatus::Failed,
        "NEUTRAL" => PullRequestCheckStatus::Neutral,
        "SKIPPED" => PullRequestCheckStatus::Skipped,
        "CANCELLED" => PullRequestCheckStatus::Cancelled,
        "TIMED_OUT" => PullRequestCheckStatus::TimedOut,
        "ACTION_REQUIRED" => PullRequestCheckStatus::ActionRequired,
        _ => PullRequestCheckStatus::Pending,
    }
}

fn is_failed_check_status(status: PullRequestCheckStatus) -> bool {
    matches!(
        status,
        PullRequestCheckStatus::Failed
            | PullRequestCheckStatus::TimedOut
            | PullRequestCheckStatus::Cancelled
            | PullRequestCheckStatus::ActionRequired
    )
}

fn parse_actions_run_and_job_ids(details_url: &str) -> (Option<u64>, Option<u64>) {
    let trimmed = details_url.split(['?', '#']).next().unwrap_or(details_url);
    let segments = trimmed.split('/').collect::<Vec<_>>();
    let mut run_id = None;
    let mut job_id = None;
    let mut index = 0;
    while index + 1 < segments.len() {
        if segments[index] == "runs"
            && let Ok(parsed) = segments[index + 1].parse::<u64>()
        {
            if index > 0 && segments[index - 1] == "actions" {
                run_id = Some(parsed);
            } else if job_id.is_none() {
                job_id = Some(parsed);
            }
        } else if (segments[index] == "job" || segments[index] == "jobs")
            && let Ok(parsed) = segments[index + 1].parse::<u64>()
        {
            job_id = Some(parsed);
        }
        index += 1;
    }
    if job_id.is_none() && run_id.is_some() && !trimmed.contains("/actions/runs/") {
        job_id = run_id;
        run_id = None;
    }
    (run_id, job_id)
}

async fn fetch_check_failure_log_tail(
    workspace_root: &Path,
    gh: &OsString,
    repo_slug: Option<&str>,
    run_id: Option<u64>,
    job_id: u64,
    max_bytes: u32,
    max_lines: u32,
) -> Result<(String, u64, bool), PrError> {
    let job_str = job_id.to_string();
    let run_str = run_id.map(|id| id.to_string());
    let mut args = vec!["run", "view"];
    if let Some(run_ref) = run_str.as_deref() {
        args.push(run_ref);
    }
    args.push("--job");
    args.push(&job_str);
    args.push("--log-failed");

    if let Ok(output) = run_gh_with_timeout(gh, workspace_root, &args, GIT_TIMEOUT).await
        && output.status.success()
    {
        let raw = String::from_utf8_lossy(&output.stdout);
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let redacted = redact_secrets(trimmed);
            let total_bytes = redacted.len() as u64;
            let (tail, truncated) =
                tail_utf8_lines_and_bytes(&redacted, max_bytes as usize, max_lines as usize);
            return Ok((tail, total_bytes, truncated));
        }
    }

    let endpoint = match repo_slug {
        Some(slug) => format!("repos/{slug}/check-runs/{job_id}"),
        None => format!("repos/{{owner}}/{{repo}}/check-runs/{job_id}"),
    };
    let api_args = ["api", "--method", "GET", &endpoint];
    let api_output = run_gh_with_timeout(gh, workspace_root, &api_args, GIT_TIMEOUT)
        .await
        .map_err(|error| PrError::runtime(format!("failed to run gh api check-runs: {error}")))?;
    if !api_output.status.success() {
        return Err(PrError::runtime(
            gh_command_error("gh run view --log-failed", &api_output).to_string(),
        ));
    }
    #[derive(Deserialize)]
    struct CheckRunOutputField {
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        summary: Option<String>,
        #[serde(default)]
        text: Option<String>,
    }
    #[derive(Deserialize)]
    struct CheckRunEnvelope {
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        conclusion: Option<String>,
        #[serde(default)]
        output: Option<CheckRunOutputField>,
    }
    let parsed: CheckRunEnvelope = serde_json::from_slice(&api_output.stdout).map_err(|error| {
        PrError::runtime(format!("gh api check-runs returned invalid JSON: {error}"))
    })?;
    let mut parts = Vec::new();
    if let Some(output) = parsed.output {
        if let Some(title) = output.title.filter(|value| !value.trim().is_empty()) {
            parts.push(title.trim().to_owned());
        }
        if let Some(summary) = output.summary.filter(|value| !value.trim().is_empty()) {
            parts.push(summary.trim().to_owned());
        }
        if let Some(text) = output.text.filter(|value| !value.trim().is_empty()) {
            parts.push(text.trim().to_owned());
        }
    }
    if parts.is_empty() {
        parts.push(format!(
            "Check {} finished with conclusion {}",
            parsed.name.as_deref().unwrap_or("job"),
            parsed.conclusion.as_deref().unwrap_or("failure")
        ));
    }
    let combined = redact_secrets(&parts.join("\n\n"));
    let total_bytes = combined.len() as u64;
    let (tail, truncated) =
        tail_utf8_lines_and_bytes(&combined, max_bytes as usize, max_lines as usize);
    Ok((tail, total_bytes, truncated))
}

struct DiffSection {
    path: RelPath,
    old_path: Option<RelPath>,
    byte_offset: usize,
    patch: String,
    hunk_count: u32,
}

fn split_unified_diff_sections(raw_diff: &str) -> Vec<DiffSection> {
    let lines = raw_diff.split_inclusive('\n').collect::<Vec<_>>();
    let mut starts = Vec::new();
    let mut offset = 0usize;
    for (index, line) in lines.iter().enumerate() {
        if line.starts_with("diff --git ") {
            starts.push((index, offset));
        }
        offset += line.len();
    }
    if starts.is_empty() {
        return Vec::new();
    }
    let mut sections = Vec::new();
    for window_idx in 0..starts.len() {
        let (start_line, byte_offset) = starts[window_idx];
        let end_line = starts
            .get(window_idx + 1)
            .map(|(line_idx, _)| *line_idx)
            .unwrap_or(lines.len());
        let slice = &lines[start_line..end_line];
        let patch = slice.concat();
        let Some((path, old_path)) = parse_diff_section_paths(slice) else {
            continue;
        };
        let hunk_count = slice.iter().filter(|line| line.starts_with("@@ ")).count() as u32;
        sections.push(DiffSection {
            path,
            old_path,
            byte_offset,
            patch,
            hunk_count,
        });
    }
    sections
}

fn parse_diff_section_paths(lines: &[&str]) -> Option<(RelPath, Option<RelPath>)> {
    let header = lines.first()?.trim_end();
    let mut minus_path: Option<String> = None;
    let mut plus_path: Option<String> = None;
    for line in lines.iter().take(12) {
        let trimmed = line.trim_end();
        if let Some(rest) = trimmed.strip_prefix("--- ") {
            minus_path = clean_diff_header_path(rest);
        } else if let Some(rest) = trimmed.strip_prefix("+++ ") {
            plus_path = clean_diff_header_path(rest);
        }
    }
    let (a_header, b_header) = parse_git_diff_header_line(header).unwrap_or((None, None));
    let new_candidate = plus_path
        .or(b_header)
        .or_else(|| minus_path.clone())
        .or_else(|| a_header.clone())?;
    let old_candidate = minus_path.or(a_header);
    let path = RelPath::new(new_candidate).ok()?;
    let old_path = old_candidate
        .and_then(|old| RelPath::new(old).ok())
        .filter(|old| old != &path);
    Some((path, old_path))
}

fn clean_diff_header_path(raw: &str) -> Option<String> {
    let token = raw.split('\t').next()?.trim().trim_matches('"');
    if token == "/dev/null" {
        return None;
    }
    let stripped = token
        .strip_prefix("a/")
        .or_else(|| token.strip_prefix("b/"))
        .unwrap_or(token);
    (!stripped.is_empty()).then(|| stripped.to_owned())
}

fn parse_git_diff_header_line(header: &str) -> Option<(Option<String>, Option<String>)> {
    let rest = header.strip_prefix("diff --git ")?;
    let (left, right) = rest.split_once(" b/")?;
    let a_path = left.trim_matches('"').strip_prefix("a/").unwrap_or(left);
    let b_path = right.trim_matches('"');
    Some((
        (!a_path.is_empty()).then(|| a_path.to_owned()),
        (!b_path.is_empty()).then(|| b_path.to_owned()),
    ))
}

fn truncate_utf8_bytes(bytes: &[u8], max_bytes: usize) -> (String, bool) {
    let truncated = bytes.len() > max_bytes;
    let slice = if truncated {
        &bytes[..max_bytes]
    } else {
        bytes
    };
    let text = match std::str::from_utf8(slice) {
        Ok(valid) => valid.to_owned(),
        Err(error) => String::from_utf8_lossy(&slice[..error.valid_up_to()]).into_owned(),
    };
    (text, truncated)
}

fn truncate_utf8_str(text: &str, max_bytes: usize) -> (String, bool) {
    if text.len() <= max_bytes {
        return (text.to_owned(), false);
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (text[..end].to_owned(), true)
}

fn slice_utf8_page(
    source: &str,
    requested_offset: usize,
    max_bytes: usize,
) -> (String, usize, Option<usize>, bool) {
    if source.is_empty() || requested_offset >= source.len() {
        return (String::new(), source.len(), None, false);
    }
    let mut start = requested_offset;
    while start > 0 && !source.is_char_boundary(start) {
        start -= 1;
    }
    let remaining = source.len() - start;
    if remaining <= max_bytes {
        return (source[start..].to_owned(), start, None, false);
    }
    let mut end = start + max_bytes;
    while end > start && !source.is_char_boundary(end) {
        end -= 1;
    }
    if let Some(newline_pos) = source[start..end].rfind('\n')
        && newline_pos > 0
    {
        end = start + newline_pos + 1;
    }
    let has_more = end < source.len();
    let next_offset = has_more.then_some(end);
    (source[start..end].to_owned(), start, next_offset, has_more)
}

fn tail_utf8_lines_and_bytes(text: &str, max_bytes: usize, max_lines: usize) -> (String, bool) {
    let mut truncated = false;
    let lines = text.lines().collect::<Vec<_>>();
    let selected_lines = if lines.len() > max_lines {
        truncated = true;
        &lines[lines.len() - max_lines..]
    } else {
        &lines[..]
    };
    let joined = selected_lines.join("\n");
    if joined.len() <= max_bytes {
        return (joined, truncated);
    }
    let mut start = joined.len() - max_bytes;
    while start < joined.len() && !joined.is_char_boundary(start) {
        start += 1;
    }
    if let Some(newline_offset) = joined[start..].find('\n')
        && start + newline_offset + 1 < joined.len()
    {
        start = start + newline_offset + 1;
    }
    (joined[start..].to_owned(), true)
}

pub(crate) fn compose_pull_request_fix_prompt(
    detail: &PullRequestDetail,
    params: &SendPullRequestFixParams,
) -> Result<String, PrError> {
    let mut selected_comments = Vec::new();
    for id in &params.comment_ids {
        let comment = detail
            .comments
            .iter()
            .find(|item| item.id == *id)
            .ok_or_else(|| {
                PrError::invalid_params(format!(
                    "comment {id} was not found on pull request #{}",
                    detail.identity.number
                ))
            })?;
        selected_comments.push(comment);
    }

    let mut selected_reviews = Vec::new();
    for id in &params.review_ids {
        let review = detail
            .reviews
            .iter()
            .find(|item| item.id == *id)
            .ok_or_else(|| {
                PrError::invalid_params(format!(
                    "review {id} was not found on pull request #{}",
                    detail.identity.number
                ))
            })?;
        selected_reviews.push(review);
    }

    let mut selected_threads = Vec::new();
    for id in &params.thread_ids {
        let thread = detail
            .review_threads
            .iter()
            .find(|item| item.id == *id)
            .ok_or_else(|| {
                PrError::invalid_params(format!(
                    "review thread {id} was not found on pull request #{}",
                    detail.identity.number
                ))
            })?;
        selected_threads.push(thread);
    }

    let mut selected_checks = Vec::new();
    for id in &params.failed_check_ids {
        let check = detail
            .checks
            .iter()
            .find(|item| {
                item.id == *id
                    || item.job_id.is_some_and(|job| job.to_string() == *id)
                    || item.name == *id
            })
            .ok_or_else(|| {
                PrError::invalid_params(format!(
                    "check {id} was not found on pull request #{}",
                    detail.identity.number
                ))
            })?;
        selected_checks.push(check);
    }

    if params.include_all_unresolved_feedback {
        for review in &detail.reviews {
            if review.state == PullRequestReviewState::ChangesRequested
                && !selected_reviews
                    .iter()
                    .any(|existing| existing.id == review.id)
            {
                selected_reviews.push(review);
            }
        }
        let has_active_threads = detail.review_threads.iter().any(|thread| !thread.outdated);
        for thread in &detail.review_threads {
            if (!thread.outdated || !has_active_threads)
                && !selected_threads
                    .iter()
                    .any(|existing| existing.id == thread.id)
            {
                selected_threads.push(thread);
            }
        }
        for check in &detail.checks {
            if is_failed_check_status(check.status)
                && !selected_checks
                    .iter()
                    .any(|existing| existing.id == check.id)
            {
                selected_checks.push(check);
            }
        }
        if selected_reviews.is_empty()
            && selected_threads.is_empty()
            && selected_checks.is_empty()
            && selected_comments.is_empty()
        {
            for comment in &detail.comments {
                if !comment.body.trim().is_empty() {
                    selected_comments.push(comment);
                }
            }
        }
    }

    let custom_prompt = params
        .prompt
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());

    if selected_comments.is_empty()
        && selected_reviews.is_empty()
        && selected_threads.is_empty()
        && selected_checks.is_empty()
        && custom_prompt.is_none()
    {
        return Err(PrError::invalid_params(
            "select at least one pull request comment, review, inline thread, failed check, or custom prompt to send",
        ));
    }

    let mut sections = Vec::new();
    sections.push(format!(
        "Address feedback on GitHub Pull Request #{}: {}\nRepository: {}\nBranches: {} -> {}\nHead SHA: {}",
        detail.identity.number,
        detail.title,
        detail.identity.repository.as_str(),
        detail.identity.head_ref_name,
        detail.identity.base_ref_name,
        detail.identity.head_ref_oid
    ));

    if !selected_threads.is_empty() {
        let mut lines = vec!["## Inline Review Threads".to_owned()];
        for thread in selected_threads {
            let location = match (thread.start_line, thread.line, thread.original_line) {
                (Some(start), Some(end), _) if start != end => {
                    format!("{}:{start}-{end}", thread.path.as_str())
                }
                (_, Some(line), _) => format!("{}:{line}", thread.path.as_str()),
                (_, None, Some(orig)) => {
                    format!("{}:{orig} (outdated)", thread.path.as_str())
                }
                _ => thread.path.as_str().to_owned(),
            };
            lines.push(format!("### Thread `{}` at `{location}`", thread.id));
            if !thread.diff_hunk.trim().is_empty() {
                lines.push(format!("```diff\n{}\n```", thread.diff_hunk.trim_end()));
            }
            for comment in &thread.comments {
                lines.push(format!(
                    "- **@{}** ({}): {}",
                    comment.author_login,
                    comment.created_at,
                    comment.body.trim()
                ));
            }
        }
        sections.push(lines.join("\n"));
    }

    if !selected_reviews.is_empty() {
        let mut lines = vec!["## Pull Request Reviews".to_owned()];
        for review in selected_reviews {
            let body = if review.body.trim().is_empty() {
                "(no review body)"
            } else {
                review.body.trim()
            };
            lines.push(format!(
                "- **@{}** [{}] (`{}`): {}",
                review.author_login, review.raw_state, review.id, body
            ));
        }
        sections.push(lines.join("\n"));
    }

    if !selected_comments.is_empty() {
        let mut lines = vec!["## Pull Request Comments".to_owned()];
        for comment in selected_comments {
            lines.push(format!(
                "- **@{}** (`{}`): {}",
                comment.author_login,
                comment.id,
                comment.body.trim()
            ));
        }
        sections.push(lines.join("\n"));
    }

    if !selected_checks.is_empty() {
        let mut lines = vec!["## Failed Checks".to_owned()];
        for check in selected_checks {
            let conclusion = check.conclusion.as_deref().unwrap_or(&check.raw_status);
            lines.push(format!("### Check `{}` ({})", check.name, conclusion));
            if let Some(log_tail) = check
                .failure_log_tail
                .as_deref()
                .filter(|value| !value.trim().is_empty())
            {
                lines.push(format!("```text\n{}\n```", log_tail.trim_end()));
            }
        }
        sections.push(lines.join("\n"));
    }

    if let Some(instructions) = custom_prompt {
        sections.push(format!("## Additional Instructions\n{instructions}"));
    }

    sections.push(
        "Inspect the local workspace, implement the necessary code and test changes to resolve the selected pull request feedback, and verify locally. Do not post GitHub comments, submit reviews, push, or merge unless explicitly requested."
            .to_owned(),
    );

    Ok(sections.join("\n\n"))
}

fn map_pr_error(error: PrError) -> (i32, String) {
    match error {
        PrError::InvalidParams(message) => (-32602, format!("invalid params: {message}")),
        PrError::StaleHead(message) => (-32043, message),
        PrError::Runtime(message) => (-32011, message),
    }
}

fn parse_rpc_params<T: serde::de::DeserializeOwned>(
    value: serde_json::Value,
) -> Result<T, (i32, String)> {
    serde_json::from_value(value).map_err(|error| (-32602, format!("invalid params: {error}")))
}

fn to_rpc_value(value: impl serde::Serialize) -> Result<serde_json::Value, (i32, String)> {
    serde_json::to_value(value).map_err(|error| (-32603, error.to_string()))
}

async fn resolve_session_workspace_and_folders(
    state: &std::sync::Arc<crate::ServerState>,
    session_id: &synchord_protocol::SessionId,
) -> Result<(AgentPath, Vec<String>), (i32, String)> {
    let root = state.durable_store.lock().await.root().to_path_buf();
    let extra_folders = crate::session_directories::read(&root, session_id);
    if let Some(session) = state.sessions.lock().await.get(session_id).cloned() {
        let snapshot = session.snapshot().await;
        return Ok((snapshot.workspace_path, extra_folders));
    }
    let stored = state
        .durable_store
        .lock()
        .await
        .session(session_id)
        .cloned();
    if let Some(stored) = stored {
        return Ok((crate::team::launch_workspace(state, &stored), extra_folders));
    }
    Err((-32001, "session not found".to_owned()))
}

async fn run_pr_rpc<T>(
    method: &'static str,
    work: impl std::future::Future<Output = Result<T, PrError>>,
) -> Result<T, (i32, String)> {
    match tokio::time::timeout(crate::rpc_budget::bounded_rpc_timeout(), work).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(map_pr_error(error)),
        Err(_) => Err((-32011, crate::rpc_budget::timeout_message(method))),
    }
}

async fn dispatch_pr_request(
    state: &std::sync::Arc<crate::ServerState>,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value, (i32, String)> {
    match method {
        "git.pr.list" => {
            let params: ListPullRequestsParams = parse_rpc_params(params)?;
            let (workspace, extra_folders) =
                resolve_session_workspace_and_folders(state, &params.session_id).await?;
            let response = run_pr_rpc(
                "git.pr.list",
                session_list_pull_requests(workspace, extra_folders, params),
            )
            .await?;
            to_rpc_value(response)
        }
        "git.pr.get" => {
            let params: GetPullRequestParams = parse_rpc_params(params)?;
            let (workspace, extra_folders) =
                resolve_session_workspace_and_folders(state, &params.session_id).await?;
            let response = run_pr_rpc(
                "git.pr.get",
                session_get_pull_request(workspace, extra_folders, params),
            )
            .await?;
            to_rpc_value(response)
        }
        "git.pr.diff" => {
            let params: ReadPullRequestDiffParams = parse_rpc_params(params)?;
            let (workspace, extra_folders) =
                resolve_session_workspace_and_folders(state, &params.session_id).await?;
            let response = run_pr_rpc(
                "git.pr.diff",
                session_read_pull_request_diff(workspace, extra_folders, params),
            )
            .await?;
            to_rpc_value(response)
        }
        "git.pr.checkLog" => {
            let params: ReadPullRequestCheckLogParams = parse_rpc_params(params)?;
            let (workspace, extra_folders) =
                resolve_session_workspace_and_folders(state, &params.session_id).await?;
            let response = run_pr_rpc(
                "git.pr.checkLog",
                session_read_pull_request_check_log(workspace, extra_folders, params),
            )
            .await?;
            to_rpc_value(response)
        }
        "git.pr.previewFix" => {
            let params: SendPullRequestFixParams = parse_rpc_params(params)?;
            let (workspace, extra_folders) =
                resolve_session_workspace_and_folders(state, &params.session_id).await?;
            let response = run_pr_rpc(
                "git.pr.previewFix",
                session_preview_pull_request_fix(workspace, extra_folders, params),
            )
            .await?;
            to_rpc_value(response)
        }
        "git.pr.sendFix" => {
            let params: SendPullRequestFixParams = parse_rpc_params(params)?;
            let session_id = params.session_id.clone();
            let (workspace, extra_folders) =
                resolve_session_workspace_and_folders(state, &session_id).await?;
            let preview = run_pr_rpc(
                "git.pr.sendFix",
                session_preview_pull_request_fix(workspace, extra_folders, params),
            )
            .await?;
            let turn_id = crate::start_turn_now(
                state,
                &session_id,
                preview.prompt.clone(),
                Vec::new(),
                None,
                crate::TurnSource::Forwarded(None),
            )
            .await
            .map_err(|refusal| (refusal.code, refusal.message))?;
            to_rpc_value(build_send_pull_request_fix_response(preview, turn_id))
        }
        "git.pr.comment" => {
            let params: CommentPullRequestParams = parse_rpc_params(params)?;
            let _mutation = state.git_mutation.lock().await;
            let (workspace, extra_folders) =
                resolve_session_workspace_and_folders(state, &params.session_id).await?;
            let response = run_pr_rpc(
                "git.pr.comment",
                session_comment_pull_request(workspace, extra_folders, params),
            )
            .await?;
            to_rpc_value(response)
        }
        "git.pr.review" => {
            let params: ReviewPullRequestParams = parse_rpc_params(params)?;
            let _mutation = state.git_mutation.lock().await;
            let (workspace, extra_folders) =
                resolve_session_workspace_and_folders(state, &params.session_id).await?;
            let response = run_pr_rpc(
                "git.pr.review",
                session_review_pull_request(workspace, extra_folders, params),
            )
            .await?;
            to_rpc_value(response)
        }
        "git.pr.merge" => {
            let params: MergePullRequestParams = parse_rpc_params(params)?;
            let _mutation = state.git_mutation.lock().await;
            let (workspace, extra_folders) =
                resolve_session_workspace_and_folders(state, &params.session_id).await?;
            let response = run_pr_rpc(
                "git.pr.merge",
                session_merge_pull_request(workspace, extra_folders, params),
            )
            .await?;
            to_rpc_value(response)
        }
        _ => Err((-32601, format!("method not found: {method}"))),
    }
}

pub(crate) async fn handle_request(
    client: &synchord_protocol::RpcClient,
    state: &std::sync::Arc<crate::ServerState>,
    request: synchord_protocol::RpcRequest,
) -> crate::RequestOutcome {
    match dispatch_pr_request(state, &request.method, request.params).await {
        Ok(value) => client.respond_success(request.id, value).await?,
        Err((code, message)) => client.respond_error(request.id, code, message).await?,
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_github_repo_slugs_from_remote_urls_and_pr_urls() {
        assert_eq!(
            parse_github_repo_slug("https://github.com/lkq9873/Synchord.git"),
            Some("lkq9873/Synchord".to_owned())
        );
        assert_eq!(
            parse_github_repo_slug("git@github.com:cli/cli.git"),
            Some("cli/cli".to_owned())
        );
        assert_eq!(
            parse_github_repo_slug("ssh://git@github.com/octocat/Hello-World"),
            Some("octocat/Hello-World".to_owned())
        );
        assert_eq!(parse_github_repo_slug("/tmp/local/repo.git"), None);
        assert_eq!(
            parse_github_repo_slug_from_pr_url("https://github.com/lkq9873/Synchord/pull/42"),
            Some("lkq9873/Synchord".to_owned())
        );
    }

    #[test]
    fn parses_viewer_login_from_gh_auth_status_without_exposing_paths() {
        let sample = "github.com\n  ✓ Logged in to github.com account lkq9873 (/home/person/.config/gh/hosts.yml)\n  - Active account: true\n";
        assert_eq!(
            parse_viewer_login_from_auth_status(sample),
            Some("lkq9873".to_owned())
        );
    }

    #[test]
    fn extracts_actions_run_and_job_ids_from_details_urls() {
        assert_eq!(
            parse_actions_run_and_job_ids(
                "https://github.com/cli/cli/actions/runs/24542031217/job/71739382214"
            ),
            (Some(24542031217), Some(71739382214))
        );
        assert_eq!(
            parse_actions_run_and_job_ids("https://github.com/cli/cli/runs/71739382214"),
            (None, Some(71739382214))
        );
    }

    #[test]
    fn groups_inline_review_comments_into_positioned_threads() {
        let comments = vec![
            RawRestReviewComment {
                id: serde_json::json!(101),
                pull_request_review_id: serde_json::json!(5001),
                in_reply_to_id: serde_json::Value::Null,
                path: "src/lib.rs".to_owned(),
                diff_hunk: "@@ -10,4 +10,5 @@\n+let value = 1;".to_owned(),
                line: Some(12),
                start_line: None,
                original_line: Some(12),
                original_start_line: None,
                side: Some("RIGHT".to_owned()),
                start_side: None,
                outdated: None,
                user: Some(GhActor {
                    login: "reviewer-a".to_owned(),
                    name: None,
                    slug: None,
                }),
                author: None,
                body: "Please guard against zero here.".to_owned(),
                created_at: "2026-10-17T01:00:00Z".to_owned(),
                updated_at: None,
                commit_id: Some("abcdef1234567".to_owned()),
                html_url: Some("https://github.com/acme/repo/pull/7#discussion_r101".to_owned()),
            },
            RawRestReviewComment {
                id: serde_json::json!(102),
                pull_request_review_id: serde_json::json!(5002),
                in_reply_to_id: serde_json::json!(101),
                path: "src/lib.rs".to_owned(),
                diff_hunk: "@@ -10,4 +10,5 @@\n+let value = 1;".to_owned(),
                line: Some(12),
                start_line: None,
                original_line: Some(12),
                original_start_line: None,
                side: Some("RIGHT".to_owned()),
                start_side: None,
                outdated: None,
                user: Some(GhActor {
                    login: "author-b".to_owned(),
                    name: None,
                    slug: None,
                }),
                author: None,
                body: "Good catch, will fix.".to_owned(),
                created_at: "2026-10-17T01:05:00Z".to_owned(),
                updated_at: None,
                commit_id: Some("abcdef1234567".to_owned()),
                html_url: None,
            },
        ];
        let (threads, truncated) = group_review_threads(comments);
        assert!(!truncated);
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0].id, "101");
        assert_eq!(threads[0].path.as_str(), "src/lib.rs");
        assert_eq!(threads[0].line, Some(12));
        assert!(!threads[0].outdated);
        assert_eq!(threads[0].comments.len(), 2);
        assert_eq!(
            threads[0].comments[1].in_reply_to_id.as_deref(),
            Some("101")
        );
    }

    #[test]
    fn splits_and_pages_unified_diff_by_file_and_byte_budget() {
        let diff = concat!(
            "diff --git a/src/a.rs b/src/a.rs\n",
            "index 1111111..2222222 100644\n",
            "--- a/src/a.rs\n",
            "+++ b/src/a.rs\n",
            "@@ -1,2 +1,2 @@\n",
            "-old_a\n",
            "+new_a\n",
            "diff --git a/src/b.rs b/src/b.rs\n",
            "index 3333333..4444444 100644\n",
            "--- a/src/b.rs\n",
            "+++ b/src/b.rs\n",
            "@@ -1,2 +1,3 @@\n",
            " keep\n",
            "+added_b\n",
        );
        let sections = split_unified_diff_sections(diff);
        assert_eq!(sections.len(), 2);
        assert_eq!(sections[0].path.as_str(), "src/a.rs");
        assert_eq!(sections[0].hunk_count, 1);
        assert_eq!(sections[1].path.as_str(), "src/b.rs");
        assert_eq!(sections[1].hunk_count, 1);

        let (page1, offset1, next1, has_more1) = slice_utf8_page(diff, 0, 120);
        assert_eq!(offset1, 0);
        assert!(has_more1);
        let next_offset = next1.expect("next page offset");
        let (page2, offset2, next2, has_more2) = slice_utf8_page(diff, next_offset, 500);
        assert_eq!(offset2, next_offset);
        assert!(!has_more2);
        assert!(next2.is_none());
        assert_eq!(format!("{page1}{page2}"), diff);
    }
}
