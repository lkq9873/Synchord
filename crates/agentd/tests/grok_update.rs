//! A real stdio agentd with an isolated POSIX native-updater fixture. No model,
//! vendor account, installed binary or user configuration is touched.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use synchord_protocol::{RpcClient, RpcInbox, connect_rpc};
use tokio::process::{Child, Command};

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
    _inbox: RpcInbox,
}

impl Harness {
    async fn new(mode: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        std::fs::write(bin.join("version"), "1.0.24").unwrap();
        std::fs::write(bin.join("mode"), mode).unwrap();
        let entry = bin.join("grok");
        std::fs::write(
            &entry,
            r#"#!/bin/sh
dir=$(dirname "$0")
case "$*" in
  'update --check --json')
    cat "$dir/report.json"
    if [ "$(cat "$dir/mode")" = mutate ]; then printf '\n# changed during check\n' >> "$0"; fi
    ;;
  '--version') printf 'grok %s (fixture) [stable]\n' "$(cat "$dir/version")" ;;
  'update --version 1.0.25')
    echo $$ > "$dir/install-pid"
    printf '%s\n' "$*" >> "$dir/installs"
    case "$(cat "$dir/mode")" in
      fail) exit 9 ;;
      wrong) exit 0 ;;
      hang) exec sleep 30 ;;
    esac
    printf '1.0.25' > "$dir/version"
    sed 's/1.0.24/1.0.25/g;s/"updateAvailable":true/"updateAvailable":false/g' "$dir/report.json" > "$dir/report.new"
    mv "$dir/report.new" "$dir/report.json"
    if [ "$(cat "$dir/mode")" = wrong_report ]; then
      sed 's/1.0.25/1.0.26/g' "$dir/report.json" > "$dir/report.new"
      mv "$dir/report.new" "$dir/report.json"
    fi
    ;;
  'agent stdio'|'agent '*' stdio'|*' agent stdio'|*' agent '*' stdio') echo $$ > "$dir/session-pid"; exec sleep 30 ;;
  'login --device-auth') echo $$ > "$dir/auth-pid"; exec sleep 30 ;;
  *) exit 8 ;;
esac
"#,
        )
        .unwrap();
        std::fs::set_permissions(&entry, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_GROK_PATH", entry)
            .env("GROK_HOME", root.path())
            .env("SYNCHORD_SESSION_LAUNCH_TIMEOUT_MS", "1800")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        let harness = Self {
            root,
            child,
            client,
            _inbox: inbox,
        };
        harness.report("1.0.24", "1.0.25", true);
        harness
    }

    fn report(&self, current: &str, latest: &str, available: bool) {
        std::fs::write(self.root.path().join("bin/report.json"), json!({"currentVersion": current, "latestVersion": latest, "updateAvailable": available, "installer": "internal", "channel": "stable", "autoUpdate": false, "error": null}).to_string()).unwrap();
    }

    async fn check(&self) -> Value {
        let initial = rpc(&self.client, "grok.update.check", json!({}))
            .await
            .unwrap();
        assert_eq!(initial["phase"], "checking");
        self.settled().await
    }

    async fn settled(&self) -> Value {
        tokio::time::timeout(Duration::from_secs(6), async {
            loop {
                let status = rpc(&self.client, "grok.update.status", json!({}))
                    .await
                    .unwrap();
                if !["checking", "installing", "verifying"]
                    .contains(&status["phase"].as_str().unwrap())
                {
                    return status;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap()
    }

    async fn wait_marker(&self, name: &str) {
        tokio::time::timeout(Duration::from_secs(3), async {
            // Redirection creates the file before echo writes its PID.
            while !std::fs::read_to_string(self.root.path().join("bin").join(name)).is_ok_and(
                |pid| pid.ends_with('\n') && pid.trim().parse::<u32>().is_ok_and(|pid| pid > 0),
            ) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }

    async fn shutdown(&mut self) {
        rpc(&self.client, "agentd.shutdown", json!({}))
            .await
            .unwrap();
        assert!(
            tokio::time::timeout(Duration::from_secs(4), self.child.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
    }
}

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Result<Value, String> {
    tokio::time::timeout(Duration::from_secs(5), client.call(method, params))
        .await
        .map_err(|_| "RPC timeout".to_owned())?
        .map_err(|error| error.to_string())
}

#[tokio::test]
async fn checked_target_is_installed_once_and_the_launch_entry_is_verified() {
    let mut h = Harness::new("success").await;
    let checked = h.check().await;
    assert_eq!(checked["phase"], "available");
    let params = json!({"checkId": checked["checkId"]});
    assert_eq!(
        rpc(&h.client, "grok.update.apply", params.clone())
            .await
            .unwrap()["phase"],
        "installing"
    );
    let done = h.settled().await;
    assert_eq!(done["phase"], "succeeded");
    assert_eq!(done["currentVersion"], "1.0.25");
    assert_eq!(done["automaticUpdates"], false);
    assert_eq!(done["installationAttempted"], true);
    assert_eq!(
        rpc(&h.client, "grok.update.apply", params).await.unwrap()["issue"],
        "stale_check"
    );
    assert_eq!(
        std::fs::read_to_string(h.root.path().join("bin/installs")).unwrap(),
        "update --version 1.0.25\n"
    );
    h.shutdown().await;
}

#[tokio::test]
async fn latest_version_and_changed_check_never_install() {
    let mut h = Harness::new("success").await;
    h.report("1.0.24", "1.0.24", false);
    let current = h.check().await;
    assert_eq!(current["phase"], "current");
    assert_eq!(
        rpc(
            &h.client,
            "grok.update.apply",
            json!({"checkId": current["checkId"]})
        )
        .await
        .unwrap()["issue"],
        "stale_check"
    );
    h.report("1.0.24", "1.0.25", true);
    let checked = h.check().await;
    h.report("1.0.24", "1.0.26", true);
    rpc(
        &h.client,
        "grok.update.apply",
        json!({"checkId": checked["checkId"]}),
    )
    .await
    .unwrap();
    let stale = h.settled().await;
    assert_eq!(stale["issue"], "stale_check");
    assert_eq!(stale["installationAttempted"], false);
    assert!(!h.root.path().join("bin/installs").exists());
    h.shutdown().await;
}

#[tokio::test]
async fn failures_and_wrong_post_install_versions_are_not_success() {
    for (mode, issue) in [
        ("fail", "update_failed"),
        ("wrong", "verification_failed"),
        ("wrong_report", "verification_failed"),
    ] {
        let mut h = Harness::new(mode).await;
        let checked = h.check().await;
        rpc(
            &h.client,
            "grok.update.apply",
            json!({"checkId": checked["checkId"]}),
        )
        .await
        .unwrap();
        let result = h.settled().await;
        assert_eq!(result["phase"], "failed");
        assert_eq!(result["issue"], issue);
        assert_eq!(result["installationAttempted"], true);
        h.shutdown().await;
    }
}

#[tokio::test]
async fn updating_blocks_new_sessions_and_auth_but_keeps_rpc_responsive_and_reaps_on_shutdown() {
    let mut h = Harness::new("hang").await;
    let checked = h.check().await;
    rpc(
        &h.client,
        "grok.update.apply",
        json!({"checkId": checked["checkId"]}),
    )
    .await
    .unwrap();
    h.wait_marker("install-pid").await;
    let pid = std::fs::read_to_string(h.root.path().join("bin/install-pid")).unwrap();
    assert!(rpc(&h.client, "state.snapshot", json!({})).await.unwrap()["projects"].is_array());
    let create = rpc(
        &h.client,
        "session.create",
        json!({"agent": "grok", "workspacePath": h.root.path().to_string_lossy()}),
    )
    .await
    .unwrap_err();
    assert!(create.contains("updating"), "{create}");
    let auth = rpc(
        &h.client,
        "agent.auth.start",
        json!({"agent":"grok", "action":"sign_in", "cols":80, "rows":24, "closeLive":true}),
    )
    .await
    .unwrap_err();
    assert!(auth.contains("updating"), "{auth}");
    assert!(!h.root.path().join("bin/session-pid").exists());
    assert!(!h.root.path().join("bin/auth-pid").exists());
    h.shutdown().await;
    assert!(
        !std::path::Path::new("/proc").join(pid.trim()).exists(),
        "updater fixture survived shutdown: PID {pid:?}"
    );
}

#[tokio::test]
async fn session_launch_and_auth_ownership_block_the_updater() {
    let mut h = Harness::new("success").await;
    let checked = h.check().await;
    let client = h.client.clone();
    let workspace = h.root.path().to_string_lossy().into_owned();
    let launching = tokio::spawn(async move {
        rpc(
            &client,
            "session.create",
            json!({"agent":"grok", "workspacePath":workspace}),
        )
        .await
    });
    h.wait_marker("session-pid").await;
    assert_eq!(
        rpc(
            &h.client,
            "grok.update.apply",
            json!({"checkId": checked["checkId"]})
        )
        .await
        .unwrap()["issue"],
        "busy_sessions"
    );
    assert!(launching.await.unwrap().is_err());
    let auth = rpc(
        &h.client,
        "agent.auth.start",
        json!({"agent":"grok", "action":"sign_in", "cols":80, "rows":24, "closeLive":true}),
    )
    .await
    .unwrap();
    h.wait_marker("auth-pid").await;
    assert_eq!(
        rpc(
            &h.client,
            "grok.update.apply",
            json!({"checkId": checked["checkId"]})
        )
        .await
        .unwrap()["issue"],
        "busy_auth"
    );
    rpc(
        &h.client,
        "terminal.close",
        json!({"terminalId":auth["terminalId"]}),
    )
    .await
    .unwrap();
    rpc(
        &h.client,
        "grok.update.apply",
        json!({"checkId": checked["checkId"]}),
    )
    .await
    .unwrap();
    assert_eq!(h.settled().await["phase"], "succeeded");
    h.shutdown().await;
}

#[tokio::test]
async fn a_binary_replaced_during_network_revalidation_invalidates_the_plan() {
    let mut h = Harness::new("success").await;
    let checked = h.check().await;
    std::fs::write(h.root.path().join("bin/mode"), "mutate").unwrap();
    rpc(
        &h.client,
        "grok.update.apply",
        json!({"checkId": checked["checkId"]}),
    )
    .await
    .unwrap();
    let result = h.settled().await;
    assert_eq!(result["issue"], "stale_check");
    assert_eq!(result["installationAttempted"], false);
    assert!(!h.root.path().join("bin/installs").exists());
    h.shutdown().await;
}
