//! Sizes from Grok's `auto_compact_completed` notice.
//!
//! The notice is `_x.ai/session_notification`. Measured on 1.0.70 and again
//! on 1.0.77: `tokens_before`, `tokens_after`, and `summary_preview` (null on
//! the runs here). An unmatched notice is journaled as unknown, and that
//! journal stores the payload as null, so the sizes are copied onto the
//! context reading first. `summary_preview` is not copied.

use serde_json::Value;
use synchord_protocol::{ContextCompaction, SessionContextReading};

/// Token counts on one `auto_compact_completed` update. Absent is unreported.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GrokCompactSizes {
    pub(crate) before_tokens: Option<u64>,
    pub(crate) after_tokens: Option<u64>,
}

/// `Some` only for `auto_compact_completed`. Other updates are left alone.
pub(crate) fn grok_compact_sizes(update: &Value) -> Option<GrokCompactSizes> {
    if update.get("sessionUpdate").and_then(Value::as_str) != Some("auto_compact_completed") {
        return None;
    }
    Some(GrokCompactSizes {
        before_tokens: json_u64(update, "tokens_before"),
        after_tokens: json_u64(update, "tokens_after"),
    })
}

fn json_u64(value: &Value, key: &str) -> Option<u64> {
    value.get(key).and_then(|number| {
        number
            .as_u64()
            .or_else(|| number.as_i64().and_then(|value| u64::try_from(value).ok()))
    })
}

/// Put the sizes on this turn's compaction record.
///
/// A record that already belongs to this turn keeps its state, trigger and
/// reason. A record for another turn is not a source of these sizes. No
/// record yet starts one in `completed`; the manual `/compact` end replaces
/// that state when it runs.
pub(crate) fn apply_grok_compact_sizes(
    reading: &mut SessionContextReading,
    turn_id: Option<String>,
    sizes: GrokCompactSizes,
) {
    // No turn id means the prompt has already finished and cleared it. The
    // record just written is the one these sizes belong to. A named turn
    // replaces a record that belongs to another turn.
    let same_turn =
        reading
            .compaction
            .as_ref()
            .is_some_and(|compaction| match (&compaction.id, &turn_id) {
                (_, None) | (None, Some(_)) => true,
                (Some(id), Some(turn)) => id == turn,
            });
    if same_turn && let Some(compaction) = reading.compaction.as_mut() {
        if sizes.before_tokens.is_some() {
            compaction.before_tokens = sizes.before_tokens;
        }
        if sizes.after_tokens.is_some() {
            compaction.after_tokens = sizes.after_tokens;
        }
        if compaction.id.is_none() {
            compaction.id = turn_id;
        }
        if compaction.state.is_empty() {
            compaction.state = "completed".into();
        }
        return;
    }
    reading.compaction = Some(ContextCompaction {
        id: turn_id,
        state: "completed".into(),
        before_tokens: sizes.before_tokens,
        after_tokens: sizes.after_tokens,
        ..Default::default()
    });
}

/// The record written when `/compact` finishes. Sizes already kept for this
/// turn stay; a previous turn's sizes do not.
pub(crate) fn manual_compact_record(
    existing: Option<&ContextCompaction>,
    turn_id: &str,
    state: &str,
    stop_reason: &str,
) -> ContextCompaction {
    let kept =
        existing.filter(|compaction| compaction.id.as_deref().is_none_or(|id| id == turn_id));
    ContextCompaction {
        id: Some(turn_id.to_owned()),
        state: state.into(),
        trigger: Some("manual".into()),
        reason: Some(stop_reason.to_owned()),
        before_tokens: kept.and_then(|compaction| compaction.before_tokens),
        after_tokens: kept.and_then(|compaction| compaction.after_tokens),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn reading() -> SessionContextReading {
        crate::session_context::empty(synchord_protocol::SessionId::new())
    }

    fn sizes(before: u64, after: u64) -> GrokCompactSizes {
        GrokCompactSizes {
            before_tokens: Some(before),
            after_tokens: Some(after),
        }
    }

    #[test]
    fn measured_notice_keeps_both_sizes_and_ignores_the_preview() {
        // 1.0.77, short `/compact`: the preview was null and the two counts
        // were the same number. A renamed camelCase field is not this notice.
        let update = json!({
            "sessionUpdate": "auto_compact_completed",
            "tokens_before": 15609,
            "tokens_after": 7634,
            "summary_preview": null,
            "tokensBefore": 1
        });
        assert_eq!(
            grok_compact_sizes(&update),
            Some(GrokCompactSizes {
                before_tokens: Some(15609),
                after_tokens: Some(7634),
            })
        );
        assert_eq!(
            grok_compact_sizes(&json!({"sessionUpdate": "turn_completed", "tokens_before": 1})),
            None
        );
    }

    #[test]
    fn sizes_land_on_the_reading_before_a_manual_record_replaces_it() {
        let mut reading = reading();
        apply_grok_compact_sizes(&mut reading, Some("turn-1".into()), sizes(55713, 7634));
        let record = manual_compact_record(
            reading.compaction.as_ref(),
            "turn-1",
            "completed",
            "end_turn",
        );
        assert_eq!(record.before_tokens, Some(55713));
        assert_eq!(record.after_tokens, Some(7634));
        assert_eq!(record.state, "completed");
        assert_eq!(record.trigger.as_deref(), Some("manual"));
        assert_eq!(record.id.as_deref(), Some("turn-1"));
    }

    #[test]
    fn a_notice_after_the_manual_record_fills_the_empty_sizes() {
        let mut reading = reading();
        reading.compaction = Some(manual_compact_record(
            None,
            "turn-1",
            "completed",
            "end_turn",
        ));
        assert_eq!(reading.compaction.as_ref().unwrap().before_tokens, None);
        apply_grok_compact_sizes(&mut reading, None, sizes(228638, 6870));
        let compaction = reading.compaction.unwrap();
        assert_eq!(compaction.before_tokens, Some(228638));
        assert_eq!(compaction.after_tokens, Some(6870));
        assert_eq!(compaction.state, "completed");
        assert_eq!(compaction.trigger.as_deref(), Some("manual"));
        assert_eq!(compaction.reason.as_deref(), Some("end_turn"));
    }

    #[test]
    fn another_turns_sizes_are_not_copied_onto_this_compact() {
        let previous = ContextCompaction {
            id: Some("turn-0".into()),
            state: "completed".into(),
            trigger: Some("manual".into()),
            before_tokens: Some(100),
            after_tokens: Some(40),
            reason: Some("end_turn".into()),
        };
        let fresh = manual_compact_record(Some(&previous), "turn-1", "completed", "end_turn");
        assert_eq!(fresh.before_tokens, None);
        assert_eq!(fresh.after_tokens, None);

        let mut reading = reading();
        reading.compaction = Some(previous);
        apply_grok_compact_sizes(&mut reading, Some("turn-1".into()), sizes(555151, 6201));
        let compaction = reading.compaction.unwrap();
        assert_eq!(compaction.id.as_deref(), Some("turn-1"));
        assert_eq!(compaction.before_tokens, Some(555151));
        assert_eq!(compaction.after_tokens, Some(6201));
    }

    #[test]
    fn a_cancelled_compact_keeps_its_state_when_sizes_arrive() {
        let mut reading = reading();
        reading.compaction = Some(manual_compact_record(
            None,
            "turn-1",
            "cancelled",
            "cancelled",
        ));
        apply_grok_compact_sizes(&mut reading, Some("turn-1".into()), sizes(16, 16));
        let compaction = reading.compaction.unwrap();
        assert_eq!(compaction.state, "cancelled");
        assert_eq!(compaction.before_tokens, Some(16));
        assert_eq!(compaction.after_tokens, Some(16));
    }
}
