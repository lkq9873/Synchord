//! Exercise the real terminal helper entry, including its process exit status.
use std::{process::Stdio, time::Duration};

use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    process::Command,
};

const SUCCESS: &str = "Antigravity sign-in succeeded. Refresh the account status.\n";
const INCOMPLETE: &str =
    "Antigravity sign-in did not complete. Refresh the account status and retry.\n";

async fn helper(lines: &str, expected: i32) {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    let ticket = uuid::Uuid::new_v4().to_string();
    let root = tempfile::tempdir().unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--antigravity-login-terminal")
        .arg(port.to_string())
        .arg(&ticket)
        .env("HOME", root.path())
        .env("USERPROFILE", root.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let owned_pid = child.id().unwrap();
    let output = tokio::time::timeout(Duration::from_secs(10), async {
        let relay = async {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = BufReader::new(socket);
            let mut supplied = String::new();
            socket.read_line(&mut supplied).await.unwrap();
            assert_eq!(supplied, format!("{ticket}\n"));
            socket.get_mut().write_all(lines.as_bytes()).await.unwrap();
        };
        let (output, ()) = tokio::join!(child.wait_with_output(), relay);
        output.unwrap()
    })
    .await
    .unwrap();
    assert_eq!(
        output.status.code(),
        Some(expected),
        "owned helper {owned_pid}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8(output.stdout).unwrap(), lines);
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn success_exits_zero_for_both_first_sign_in_and_account_change() {
    // Both relay paths use the same success line. URLs remain optional when a
    // changed account is read back before Login or its link arrives.
    helper(SUCCESS, 0).await;
    helper(
        &format!("https://accounts.google.com/fixture\n{SUCCESS}"),
        0,
    )
    .await;
}

#[tokio::test]
async fn incomplete_and_withdrawn_flows_exit_one_instead_of_implicit_success() {
    helper(INCOMPLETE, 1).await;
    helper("", 1).await;
    helper(
        "Antigravity sign-in. Open the following link in your browser.\n",
        1,
    )
    .await;
}

#[tokio::test]
async fn a_truncated_or_quoted_success_line_is_not_a_completed_sign_in() {
    helper(SUCCESS.trim_end(), 1).await;
    helper(&format!("> {SUCCESS}"), 1).await;
}
