//! Bounded, generation-free native usage reads. Keep failures distinct from
//! absent plan windows and never forward the native error body.
use super::{HEALTH_TIMEOUT, MAX_HEALTH_OUTPUT};
use crate::process_tree::ProcessTree;
use serde_json::{Value, json};
use std::{path::Path, process::Stdio, time::Duration};
use synchord_protocol::{AgentQuotaWindow, QuotaUnavailableReason as Reason};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::Command,
    time::timeout,
};

pub(super) async fn read(path: &Path) -> Result<Value, Reason> {
    let mut child = ProcessTree::spawn(
        Command::new(path)
            .args([
                "-p",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--verbose",
                "--permission-mode",
                "dontAsk",
                "--tools",
                "",
                "--strict-mcp-config",
                "--mcp-config",
                r#"{"mcpServers":{}}"#,
                "--settings",
                r#"{"disableAllHooks":true}"#,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
    )
    .map_err(|_| Reason::ProcessFailed)?;
    let (Some(mut stdin), Some(stdout)) = (child.stdin(), child.stdout()) else {
        return Err(Reason::ProcessFailed);
    };
    let response = timeout(HEALTH_TIMEOUT, async {
        let request = json!({
            "type":"control_request", "request_id":"synchord-health-usage",
            "request":{"subtype":"get_usage", "skip_behaviors":true}
        });
        stdin
            .write_all(format!("{request}\n").as_bytes())
            .await
            .map_err(|_| Reason::ProcessFailed)?;
        // Bound the entire stream, including a line without a newline, before
        // allocating it. No prompt or initialize/model generation is needed.
        let mut reader = BufReader::new(stdout).take((MAX_HEALTH_OUTPUT + 1) as u64);
        let mut line = Vec::new();
        let mut total = 0;
        loop {
            line.clear();
            let count = reader
                .read_until(b'\n', &mut line)
                .await
                .map_err(|_| Reason::ProcessFailed)?;
            total += count;
            if total > MAX_HEALTH_OUTPUT {
                return Err(Reason::OutputTooLarge);
            }
            if count == 0 {
                return Err(Reason::ProcessFailed);
            }
            let value: Value =
                serde_json::from_slice(&line).map_err(|_| Reason::InvalidResponse)?;
            if value["type"] == "control_response"
                && value["response"]["request_id"] == "synchord-health-usage"
            {
                if value["response"]["subtype"] == "error" {
                    return Err(Reason::ControlError);
                }
                return value
                    .pointer("/response/response")
                    .filter(|v| v.is_object())
                    .cloned()
                    .ok_or(Reason::InvalidResponse);
            }
        }
    })
    .await
    .unwrap_or(Err(Reason::TimedOut));
    child.start_kill();
    let _ = timeout(Duration::from_secs(1), child.wait()).await;
    response
}

pub(crate) fn unavailable_reason(value: &Value, windows: &[AgentQuotaWindow]) -> Option<Reason> {
    if !windows.is_empty() {
        return None;
    }
    if !value.is_object() {
        return Some(Reason::InvalidResponse);
    }
    if value["rate_limits_available"] == false {
        return Some(Reason::UnavailableForAuth);
    }
    if value
        .get("rate_limits")
        .or_else(|| value.get("rateLimits"))
        .is_some_and(Value::is_object)
    {
        Some(Reason::NoWindows)
    } else {
        Some(Reason::NativeUnavailable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_measurements_do_not_claim_zero_or_a_fetch_cause() {
        for (value, reason) in [
            (
                json!({"rate_limits_available":true,"rate_limits":null,"private":"PRIVATE"}),
                Reason::NativeUnavailable,
            ),
            (
                json!({"rate_limits_available":false,"rate_limits":null}),
                Reason::UnavailableForAuth,
            ),
            (
                json!({"rate_limits":{"five_hour":null,"seven_day":null}}),
                Reason::NoWindows,
            ),
            (json!(null), Reason::InvalidResponse),
        ] {
            let windows = crate::agent_health::parse_claude_quotas(&value);
            assert!(windows.is_empty());
            let result = unavailable_reason(&value, &windows);
            assert_eq!(result, Some(reason));
            assert!(!serde_json::to_string(&result).unwrap().contains("PRIVATE"));
        }
        let value =
            json!({"rate_limits":{"five_hour":{"utilization":0},"seven_day":{"utilization":42}}});
        let windows = crate::agent_health::parse_claude_quotas(&value);
        assert_eq!(windows[0].remaining_percent, Some(100));
        assert_eq!(unavailable_reason(&value, &windows), None);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn control_failures_eof_bad_json_and_oversize_have_distinct_reasons() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("claude");
        for (script, expected) in [
            (
                "print('{\"type\":\"control_response\",\"response\":{\"request_id\":\"synchord-health-usage\",\"subtype\":\"error\",\"error\":\"PRIVATE\"}}')",
                Reason::ControlError,
            ),
            ("pass", Reason::ProcessFailed),
            ("print('PRIVATE non-json error')", Reason::InvalidResponse),
            ("print('x'*65537, end='')", Reason::OutputTooLarge),
        ] {
            crate::process_tree::testing::executable(
                &path,
                &format!("#!/usr/bin/python3\nimport sys\nsys.stdin.readline()\n{script}\n"),
            );
            assert_eq!(read(&path).await.unwrap_err(), expected);
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn account_health_preserves_auth_and_explains_absent_native_windows() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("claude");
        for (payload, expected) in [
            (
                json!({"rate_limits_available":true,"rate_limits":null}),
                Some(Reason::NativeUnavailable),
            ),
            (
                json!({"rate_limits_available":false,"rate_limits":null}),
                Some(Reason::UnavailableForAuth),
            ),
            (
                json!({"rate_limits":{"five_hour":null,"seven_day":null}}),
                Some(Reason::NoWindows),
            ),
            (
                json!({"rate_limits":{"five_hour":{"utilization":12},"seven_day":{"utilization":63}}}),
                None,
            ),
        ] {
            let script = format!(
                r#"#!/usr/bin/python3
import sys,json
if sys.argv[1:] == ['auth','status','--json']:
 print(json.dumps({{'loggedIn':True,'authMethod':'claude.ai','subscriptionType':'max'}}))
else:
 r=json.loads(sys.stdin.readline())
 assert r['type']=='control_request' and r['request']['subtype']=='get_usage'
 print(json.dumps({{'type':'control_response','response':{{'subtype':'success','request_id':r['request_id'],'response':json.loads({payload:?})}}}}))
"#,
                payload = payload.to_string()
            );
            crate::process_tree::testing::executable(&path, &script);
            let card =
                crate::agent_health::check_claude(synchord_protocol::AgentKind::Claude, &path)
                    .await;
            assert_eq!(card.auth, synchord_protocol::AgentAuthState::SignedIn);
            assert_eq!(card.subscription.as_deref(), Some("Claude Max"));
            assert_eq!(card.quotas_unavailable_reason, expected);
            assert_eq!(card.quotas.len(), if expected.is_none() { 2 } else { 0 });
        }
    }
}
