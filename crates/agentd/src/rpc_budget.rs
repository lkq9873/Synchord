use std::future::Future;
use std::time::Duration;

/// Overall ceiling for multi-step Git, Git-mutation, and file-search RPCs.
///
/// Individual Git subprocesses still use a 30-second `GIT_TIMEOUT`. These
/// methods run several of those (including a revalidating `status()`), or walk
/// tens of thousands of directory entries, so the RPC itself needs a bound the
/// Desktop timeout can exceed.
pub(crate) const DEFAULT_BOUNDED_RPC_TIMEOUT: Duration = Duration::from_secs(45);
const BOUNDED_RPC_TIMEOUT_ENV: &str = "SYNCHORD_BOUNDED_RPC_TIMEOUT_MS";

pub(crate) fn bounded_rpc_timeout() -> Duration {
    parse_bounded_rpc_timeout(std::env::var(BOUNDED_RPC_TIMEOUT_ENV).ok().as_deref())
}

pub(crate) fn parse_bounded_rpc_timeout(raw: Option<&str>) -> Duration {
    raw.and_then(|value| value.parse().ok())
        .filter(|ms: &u64| (200..=120_000).contains(ms))
        .map(Duration::from_millis)
        .unwrap_or(DEFAULT_BOUNDED_RPC_TIMEOUT)
}

pub(crate) fn timeout_message(method: &str) -> String {
    timeout_message_with(method, bounded_rpc_timeout())
}

pub(crate) async fn run<T, E: ToString>(
    method: &'static str,
    work: impl Future<Output = Result<T, E>>,
) -> Result<T, String> {
    run_with_timeout(method, bounded_rpc_timeout(), work).await
}

pub(crate) async fn run_with_timeout<T, E: ToString>(
    method: &'static str,
    budget: Duration,
    work: impl Future<Output = Result<T, E>>,
) -> Result<T, String> {
    match tokio::time::timeout(budget, work).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(error.to_string()),
        Err(_) => Err(timeout_message_with(method, budget)),
    }
}

/// `budget`, with the repository's hooks' own limit added when the person
/// chose to run them (`git::repository_hooks`): a call that commits, pushes,
/// switches a branch, merges or makes a worktree may wait on a hook that
/// lints or tests.
pub(crate) fn with_hooks(budget: Duration) -> Duration {
    if crate::git::repository_hooks::on() {
        budget + crate::git::own::HOOKS_TIMEOUT
    } else {
        budget
    }
}

/// [`run`] for a call whose git may run the repository's hooks.
pub(crate) async fn run_with_hooks<T, E: ToString>(
    method: &'static str,
    work: impl Future<Output = Result<T, E>>,
) -> Result<T, String> {
    run_with_timeout(method, with_hooks(bounded_rpc_timeout()), work).await
}

fn timeout_message_with(method: &str, budget: Duration) -> String {
    format!("{method} timed out after {} seconds", budget.as_secs_f64())
}

#[cfg(test)]
mod tests {
    use super::{
        DEFAULT_BOUNDED_RPC_TIMEOUT, parse_bounded_rpc_timeout, run, run_with_timeout,
        timeout_message,
    };
    use std::time::{Duration, Instant};

    #[test]
    fn bounded_rpc_timeout_is_overridable_within_range() {
        assert_eq!(parse_bounded_rpc_timeout(None), DEFAULT_BOUNDED_RPC_TIMEOUT);
        assert_eq!(
            parse_bounded_rpc_timeout(Some("400")),
            Duration::from_millis(400)
        );
        assert_eq!(
            parse_bounded_rpc_timeout(Some("1")),
            DEFAULT_BOUNDED_RPC_TIMEOUT
        );
        assert_eq!(
            parse_bounded_rpc_timeout(Some("not-a-number")),
            DEFAULT_BOUNDED_RPC_TIMEOUT
        );
        assert_eq!(
            parse_bounded_rpc_timeout(Some("200000")),
            DEFAULT_BOUNDED_RPC_TIMEOUT
        );
    }

    #[test]
    fn timeout_message_names_the_method_and_budget() {
        let message = timeout_message("git.status");
        assert!(message.contains("git.status"));
        assert!(message.contains("timed out"));
        assert!(message.contains("45"));
    }

    #[tokio::test]
    async fn run_returns_a_timeout_before_slow_work_finishes() {
        let started = Instant::now();
        let result = run_with_timeout("git.status", Duration::from_millis(80), async {
            tokio::time::sleep(Duration::from_secs(2)).await;
            Ok::<_, String>("done")
        })
        .await;
        let error = result.expect_err("slow work must not complete");
        assert!(error.contains("git.status"));
        assert!(error.contains("timed out"));
        assert!(started.elapsed() < Duration::from_millis(500));
    }

    #[tokio::test]
    async fn run_preserves_inner_errors() {
        let result = run("git.status", async { Err::<(), _>("git status failed") }).await;
        assert_eq!(result, Err("git status failed".to_owned()));
    }
}
