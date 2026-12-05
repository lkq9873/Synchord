//! Live quota telemetry stays outside the session journal and durable state.
use std::sync::atomic::Ordering;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use synchord_protocol::{
    QuotaUnavailableReason, SessionQuota, SessionQuotaNotification, SessionQuotaStatus,
};

use super::ClaudeSession;

#[derive(Default)]
pub(super) struct UsageObserver {
    reading: SessionQuota,
    running: bool,
    requested: bool,
}

impl ClaudeSession {
    pub async fn quota(&self, refresh: bool) -> SessionQuota {
        if refresh {
            self.refresh_quota().await;
        }
        self.usage.lock().await.reading.clone()
    }

    /// Coalesce refreshes, including one follow-up if a result arrived while a
    /// query was in flight. Never await a control reply on the stdout pump.
    pub(super) async fn refresh_quota(&self) {
        let mut usage = self.usage.lock().await;
        if self.closing.load(Ordering::Relaxed) {
            return;
        }
        usage.requested = true;
        if usage.running {
            return;
        }
        usage.running = true;
        usage.reading.status = SessionQuotaStatus::Loading;
        self.notify_quota(&mut usage).await;
        let session = self.clone();
        tokio::spawn(async move {
            loop {
                {
                    let mut usage = session.usage.lock().await;
                    if !usage.requested || session.closing.load(Ordering::Relaxed) {
                        usage.running = false;
                        break;
                    }
                    usage.requested = false;
                    usage.reading.status = SessionQuotaStatus::Loading;
                    session.notify_quota(&mut usage).await;
                }
                let reply = session
                    .call_control(json!({"subtype": "get_usage", "skip_behaviors": true}))
                    .await;
                session.record_quota(reply.as_ref().ok()).await;
            }
        });
    }

    pub(super) async fn record_quota(&self, reply: Option<&Value>) {
        let mut usage = self.usage.lock().await;
        if self.closing.load(Ordering::Relaxed) {
            return;
        }
        if let Some(value) = reply {
            let windows = crate::agent_health::parse_claude_quotas(value);
            usage.reading.unavailable_reason =
                crate::agent_health::claude_usage::unavailable_reason(value, &windows);
            if windows.is_empty() {
                // An inapplicable plan or an unavailable reading is not zero
                // consumption. Keep the previous reading visibly stale.
                usage.reading.status = SessionQuotaStatus::Unavailable;
            } else {
                usage.reading.windows = windows;
                usage.reading.read_at_ms = Some(
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_millis()
                        .min(u64::MAX as u128) as u64,
                );
                usage.reading.status = SessionQuotaStatus::Ready;
            }
        } else {
            // Vendor errors can contain account details. Only the status is
            // exposed here; this surface is not an authentication report.
            usage.reading.status = SessionQuotaStatus::Error;
            usage.reading.unavailable_reason = Some(QuotaUnavailableReason::ControlError);
        }
        self.notify_quota(&mut usage).await;
    }

    pub(super) async fn close_quota(&self) {
        let mut usage = self.usage.lock().await;
        usage.requested = false;
        usage.reading.status = SessionQuotaStatus::Closed;
        usage.reading.unavailable_reason = None;
        self.notify_quota(&mut usage).await;
    }

    async fn notify_quota(&self, usage: &mut UsageObserver) {
        usage.reading.revision += 1;
        let notification = SessionQuotaNotification {
            session_id: self.snapshot.lock().await.session_id.clone(),
            quota: usage.reading.clone(),
        };
        let _ = self
            .desktop
            .notify("session.quota", serde_json::to_value(notification).unwrap())
            .await;
    }
}
