use crate::{AgentHealth, QuotaUnavailableReason, SessionQuota};
use serde_json::json;

#[test]
fn older_quota_readings_remain_readable_without_a_failure_reason() {
    let reading: SessionQuota = serde_json::from_value(json!({
        "revision":1,"status":"unavailable","windows":[]
    }))
    .unwrap();
    assert_eq!(reading.unavailable_reason, None);
    assert!(
        serde_json::to_value(reading)
            .unwrap()
            .get("unavailableReason")
            .is_none()
    );
    let mut card: AgentHealth = serde_json::from_value(json!({
        "id":"claude","available":true,"auth":"signed_in","quotas":[],"detail":"signed in","actions":[]
    })).unwrap();
    assert_eq!(card.quotas_unavailable_reason, None);
    card.quotas_unavailable_reason = Some(QuotaUnavailableReason::NativeUnavailable);
    assert_eq!(
        serde_json::to_value(card).unwrap()["quotasUnavailableReason"],
        "native_unavailable"
    );
}
