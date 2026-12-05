//! A service-owned check, with bounded memory, time and process lifetime.
use crate::process_tree::ProcessTree;
use std::{
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};
use synchord_protocol::{RunCheckCommand, RunCheckResult, RunCheckStatus};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    sync::watch,
};

const TAIL_BYTES: usize = 16 * 1024;

async fn tail(
    mut input: impl AsyncRead + Unpin,
    kept: std::sync::Arc<std::sync::Mutex<(Vec<u8>, u64)>>,
) {
    let mut chunk = [0; 4096];
    while let Ok(count) = input.read(&mut chunk).await {
        if count == 0 {
            break;
        }
        let mut output = kept.lock().expect("check output lock");
        output.1 += count as u64;
        output.0.extend_from_slice(&chunk[..count]);
        let excess = output.0.len().saturating_sub(TAIL_BYTES);
        output.0.drain(..excess);
    }
}

pub(super) async fn run(
    spec: &RunCheckCommand,
    cwd: &Path,
    mut stop: watch::Receiver<bool>,
) -> RunCheckResult {
    let began = Instant::now();
    let mut command = crate::shell_command::command(&spec.command);
    command
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut result = RunCheckResult {
        status: RunCheckStatus::Failed,
        exit_code: None,
        stdout_tail: String::new(),
        stderr_tail: String::new(),
        output_bytes: 0,
        output_truncated: false,
        elapsed_ms: 0,
    };
    if *stop.borrow() {
        result.status = RunCheckStatus::Stopped;
        return result;
    }
    let mut child = match ProcessTree::spawn(&mut command) {
        Ok(child) => child,
        Err(error) => {
            result.stderr_tail = error.to_string();
            return result;
        }
    };
    let stdout = std::sync::Arc::new(std::sync::Mutex::new((Vec::new(), 0)));
    let stderr = std::sync::Arc::new(std::sync::Mutex::new((Vec::new(), 0)));
    let mut out = tokio::spawn(tail(child.stdout().expect("piped stdout"), stdout.clone()));
    let mut err = tokio::spawn(tail(child.stderr().expect("piped stderr"), stderr.clone()));
    tokio::select! {
        outcome = child.wait() => match outcome {
            Ok(status) => { result.exit_code = status.code(); result.status = if status.success() { RunCheckStatus::Passed } else { RunCheckStatus::Failed }; }
            Err(error) => result.stderr_tail = error.to_string(),
        },
        _ = tokio::time::sleep(Duration::from_secs(spec.timeout_seconds.into())) => result.status = RunCheckStatus::TimedOut,
        _ = stop.changed() => result.status = RunCheckStatus::Stopped,
    }
    child.start_kill();
    let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
    // A descendant may hold a pipe; it must not defeat the check's deadline.
    let _ = tokio::time::timeout(Duration::from_secs(1), async {
        let _ = tokio::join!(&mut out, &mut err);
    })
    .await;
    out.abort();
    err.abort();
    let out = stdout.lock().expect("check output lock");
    let err = stderr.lock().expect("check output lock");
    result.stdout_tail = String::from_utf8_lossy(&out.0).into_owned();
    result
        .stderr_tail
        .push_str(&String::from_utf8_lossy(&err.0));
    result.output_bytes = out.1 + err.1;
    result.output_truncated = out.1 > out.0.len() as u64 || err.1 > err.0.len() as u64;
    result.elapsed_ms = began.elapsed().as_millis() as u64;
    result
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn check_preserves_cmd_and_powershell_quotes() {
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path().join("check space 版本");
        std::fs::create_dir(&cwd).unwrap();
        let spec = RunCheckCommand {
            command: "cmd.exe /D /C \"echo CMD_CHECK_OK\" && powershell.exe -NoLogo -NoProfile -NonInteractive -Command \"[IO.File]::WriteAllText('file space.txt', 'quoted value'); Write-Output PS_CHECK_OK\"".into(),
            timeout_seconds: 60,
        };
        let (_stop, receiver) = watch::channel(false);
        let result = run(&spec, &cwd, receiver.clone()).await;
        assert_eq!(result.status, RunCheckStatus::Passed, "{result:?}");
        assert!(result.stdout_tail.contains("CMD_CHECK_OK"), "{result:?}");
        assert!(result.stdout_tail.contains("PS_CHECK_OK"), "{result:?}");
        assert_eq!(
            std::fs::read_to_string(cwd.join("file space.txt")).unwrap(),
            "quoted value"
        );
        let spec = RunCheckCommand {
            command: "powershell.exe -NoLogo -NoProfile -NonInteractive -Command \"exit 7\"".into(),
            timeout_seconds: 60,
        };
        let result = run(&spec, &cwd, receiver).await;
        assert_eq!(result.status, RunCheckStatus::Failed, "{result:?}");
        assert_eq!(result.exit_code, Some(7));
    }
}
