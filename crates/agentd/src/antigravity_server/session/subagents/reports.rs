//! Reports belong to their task, independently of the preview workflow's
//! unreliable forwarding to its parent. Only whole public assistant text is
//! retained; reasoning, agent messages and tool output are not reports.
use serde_json::Value;
use synchord_protocol::{SessionTask, ToolText};

const REPORT_BYTES: usize = 64 * 1024;
const SNAPSHOT_REPORT_BYTES: usize = 128 * 1024;
const OMITTED: &str = "Report omitted from this snapshot: retained report limit.";

#[derive(Default)]
pub(super) struct Report {
    index: Option<u32>,
    text: Option<ToolText>,
}

impl Report {
    pub(super) fn observe(&mut self, index: u32, step: &Value) {
        if step["status"].as_str() != Some("CORTEX_STEP_STATUS_DONE")
            || self.index.is_some_and(|old| old > index)
        {
            return;
        }
        let Some(planner) = step.get("plannerResponse") else {
            return;
        };
        self.index = Some(index);
        // An explicitly filtered empty response retracts the original text.
        let text = planner
            .get("modifiedResponse")
            .unwrap_or(&planner["response"]);
        self.text = text
            .as_str()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(|text| crate::tool_text::head_and_tail(text, REPORT_BYTES));
    }

    /// Sets fallback text from parent-stream summaries when the child's own
    /// steps are unavailable, without replacing a directly observed report.
    pub(super) fn observe_fallback(&mut self, text: &str) {
        if self.index.is_some() {
            return;
        }
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            self.text = Some(crate::tool_text::head_and_tail(trimmed, REPORT_BYTES));
        }
    }

    pub(super) fn text(&self) -> Option<ToolText> {
        self.text.clone()
    }
}

/// Keep the newest reports within the journal's encoded event budget. Older
/// omitted reports keep an explicit notice and their known omission count.
pub(super) fn bound(tasks: &mut [SessionTask]) {
    let mut remaining = SNAPSHOT_REPORT_BYTES;
    for task in tasks.iter_mut().rev() {
        let Some(report) = task.report.as_mut() else {
            continue;
        };
        let size = serde_json::to_vec(report).map_or(usize::MAX, |bytes| bytes.len());
        if size <= remaining {
            remaining -= size;
        } else {
            let original = match (report.text.as_str(), report.omitted_bytes) {
                (OMITTED, Some(omitted)) => omitted,
                (_, omitted) => {
                    let marker = if omitted.is_some() {
                        "\n…\n".len()
                    } else {
                        0
                    };
                    report.text.len().saturating_sub(marker) as u64 + omitted.unwrap_or_default()
                }
            };
            *report = ToolText {
                text: OMITTED.into(),
                omitted_bytes: Some(original),
                output_readable: false,
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn message(status: &str, body: Value) -> Value {
        json!({"status":format!("CORTEX_STEP_STATUS_{status}"),"plannerResponse":body})
    }

    /// Public planner payload from the owned 2.22.0 team's conversation DB,
    /// decoded without its reasoning, metadata or other steps.
    #[test]
    fn the_native_team_report_keeps_the_review_verdict_beyond_a_summary() {
        let step: Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/antigravity-server-team-report.json"
        )))
        .unwrap();
        let mut report = Report::default();
        report.observe(92, &step);
        let text = report.text().unwrap();
        assert!(text.text.len() > 600);
        assert!(text.text.contains("3 independent review rounds"));
        assert!(text.text.contains("VICTORY CONFIRMED"));
        assert!(text.omitted_bytes.is_none());
    }

    #[test]
    fn many_escaped_reports_fit_the_journal_and_omission_counts_survive_rebounding() {
        let mut tasks: Vec<SessionTask> = (0..64)
            .map(|i| {
                serde_json::from_value(
                    json!({"id":format!("task-{i}"), "description":"Reporter", "ambient":false,
                "report":{"text":"\u{0001}".repeat(30_000)}}),
                )
                .unwrap()
            })
            .collect();
        bound(&mut tasks);
        assert!(serde_json::to_vec(&tasks).unwrap().len() < 1024 * 1024);
        assert_eq!(
            tasks[0].report.as_ref().unwrap().omitted_bytes,
            Some(30_000)
        );
        let newest = serde_json::from_value(
            json!({"id":"newest", "description":"Reporter", "ambient":false,
            "report":{"text":"z".repeat(SNAPSHOT_REPORT_BYTES-100)}}),
        )
        .unwrap();
        tasks.push(newest);
        bound(&mut tasks);
        assert_eq!(
            tasks[0].report.as_ref().unwrap().omitted_bytes,
            Some(30_000)
        );
        assert!(
            tasks
                .last()
                .unwrap()
                .report
                .as_ref()
                .unwrap()
                .omitted_bytes
                .is_none()
        );
    }

    #[test]
    fn only_complete_public_messages_are_reports_and_revisions_do_not_regress() {
        let mut report = Report::default();
        report.observe(
            2,
            &message(
                "RUNNING",
                json!({"response":"unfinished", "rawThinking":"private"}),
            ),
        );
        assert!(report.text().is_none());
        report.observe(2, &message("DONE", json!({"response":"raw", "modifiedResponse":"verified report", "rawThinking":"private"})));
        assert_eq!(report.text().unwrap().text, "verified report");
        report.observe(1, &message("DONE", json!({"response":"older"})));
        assert_eq!(report.text().unwrap().text, "verified report");
        report.observe(
            2,
            &message("DONE", json!({"response":"raw", "modifiedResponse":""})),
        );
        assert!(report.text().is_none());
        report.observe(1, &message("DONE", json!({"response":"older"})));
        assert!(report.text().is_none());
        let long = format!("{}FINAL_REPORT", "中文🦀".repeat(10_000));
        report.observe(3, &message("DONE", json!({"response":long})));
        let text = report.text().unwrap();
        assert!(text.text.ends_with("FINAL_REPORT"));
        assert_eq!(
            text.text.len() - "\n…\n".len() + text.omitted_bytes.unwrap() as usize,
            long.len()
        );
    }

    #[test]
    fn fallback_report_is_used_until_direct_planner_step_is_observed() {
        let mut report = Report::default();
        report.observe_fallback("   \n ");
        assert!(report.text().is_none());
        report.observe_fallback("WIN_SUB_OK");
        assert_eq!(report.text().unwrap().text, "WIN_SUB_OK");
        report.observe(0, &message("DONE", json!({"response": "direct report"})));
        assert_eq!(report.text().unwrap().text, "direct report");
        report.observe_fallback("stale summary");
        assert_eq!(report.text().unwrap().text, "direct report");
    }
}
