//! Muse Code's workflows and subagents over MSP (tdd SS4.5.7–4.5.8,
//! SS3.19), in Synchord's terms.
//!
//! Measured on Muse Code 1.3.0 (`muse-spark-1.2` at `minimal`):
//! asked to spawn a subagent, the model launched a `workflow` item (a
//! "model-chosen generated workflow", `triggerSource: guidanceAuto`) whose
//! `children[]` are the agents it runs, each keyed by `(childId, attempt)`
//! with a lifecycle `status` (`scheduled`, `started`, `usage`, `completed`,
//! `terminal`) and, at its end, `terminal`, `durationMs`, `resultRef` and
//! `usage`. The turn that launched it ended at once; the workflow's
//! `item/completed` came later under that turn, its `message` carrying a
//! `<workflow-launch-reconciled>` record with the final summary, and Muse then
//! began a turn of its own about the result. `workflow/cancel` takes the
//! item's `workflowRunId`.

use serde_json::Value;
use synchord_protocol::{ToolDetail, ToolText};

use crate::tool_text;

/// A workflow as its item reports it.
pub(crate) struct Workflow {
    /// The run `workflow/cancel` names.
    pub run_id: String,
    /// What it is, in Muse's words: its `fallbackText` without the kind.
    pub name: String,
    pub children: Vec<Child>,
    /// The final summary Muse reconciled at the end, when it did.
    pub summary: Option<String>,
    pub failure: Option<String>,
    /// Held by `workflow/pause`: the item stays `inProgress` with `paused`.
    pub paused: bool,
}

#[derive(Clone)]
pub(crate) struct Child {
    pub label: String,
    /// The lifecycle status, or the terminal once it has one.
    pub state: String,
    pub duration_ms: Option<u64>,
    pub tokens: Option<u64>,
    /// What `workflow/childControl` names: the child and the attempt the
    /// entry is. Empty when the item omits them; such an entry is never a
    /// retry target.
    pub child_id: String,
    pub attempt: u64,
    /// A retry may name it: no terminal, and scheduled or started -- a
    /// `usage` entry only folds an attempt a retry superseded.
    pub live: bool,
}

/// An item a run continues in after `workflow/resume` (1.4.6+): a new
/// item under the run's own id, carrying `resumeFromRunId` back to it.
/// Revisions restart at 1 in the new item, so the held item's revision
/// must not retire it as stale. Measured on 1.4.6.
pub(crate) fn is_resume_item(item: &Value, run_id: &str) -> bool {
    item.get("resumeFromRunId").and_then(Value::as_str) == Some(run_id)
}

/// A resume's reconciler: the first continuation item, completing at
/// once with no children. It is routing, not work: it must not end the
/// task, wipe the run's children, or draw a row.
pub(crate) fn is_reconciler(item: &Value) -> bool {
    let Some(run) = item.get("workflowRunId").and_then(Value::as_str) else {
        return false;
    };
    is_resume_item(item, run)
        && item.get("status").and_then(Value::as_str) == Some("completed")
        && item
            .get("children")
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
}

/// The one child a retry names: a run with a single child whose latest
/// attempt is live. Measured on 1.4.4: retrying it folds the
/// attempt to `usage` and starts the next; anything else is refused
/// (`stale_attempt`, `invalid_target`) or, past the end, gone
/// (`missing_run`).
pub(crate) fn retry_target(children: &[Child]) -> Option<(&str, u64)> {
    let mut ids = std::collections::HashSet::new();
    for child in children {
        if child.child_id.is_empty() || child.attempt == 0 {
            return None;
        }
        ids.insert(child.child_id.as_str());
    }
    if ids.len() != 1 {
        return None;
    }
    let latest = children.iter().max_by_key(|child| child.attempt)?;
    latest
        .live
        .then_some((latest.child_id.as_str(), latest.attempt))
}

impl Workflow {
    pub(crate) fn read(item: &Value) -> Option<Self> {
        if item.get("kind").and_then(Value::as_str) != Some("workflow") {
            return None;
        }
        fn text(value: Option<&Value>) -> Option<&str> {
            value
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
        }
        let run_id = text(item.get("workflowRunId"))?.to_owned();
        let name = text(item.get("fallbackText"))
            .map(|text| text.strip_prefix("Workflow:").unwrap_or(text).trim())
            .or_else(|| text(item.get("entryId")))
            .unwrap_or("workflow");
        let children = item
            .get("children")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .take(64)
            .enumerate()
            .map(|(index, child)| {
                let terminal = text(child.get("terminal"));
                let status = text(child.get("status"));
                // `started` and `usage` are both a child at work.
                let state = terminal
                    .or(match status {
                        Some("started" | "usage") => Some("running"),
                        other => other,
                    })
                    .unwrap_or("unknown");
                let usage = child.get("usage");
                let tokens = usage.and_then(|usage| {
                    Some(
                        usage.get("inputTokens")?.as_u64()?
                            + usage
                                .get("outputTokens")
                                .and_then(Value::as_u64)
                                .unwrap_or(0),
                    )
                });
                Child {
                    // Its id is a UUID, which says nothing to a reader.
                    label: text(child.get("label")).map_or_else(
                        || format!("agent {}", index + 1),
                        |label| tool_text::truncate_line(label, 120),
                    ),
                    state: state.chars().take(64).collect(),
                    duration_ms: child.get("durationMs").and_then(Value::as_u64),
                    tokens,
                    child_id: text(child.get("childId")).unwrap_or_default().to_owned(),
                    attempt: child.get("attempt").and_then(Value::as_u64).unwrap_or(0),
                    live: terminal.is_none() && matches!(status, Some("scheduled" | "started")),
                }
            })
            .collect();
        let record = item
            .get("message")
            .and_then(Value::as_str)
            .and_then(reconciled);
        let summary = record
            .as_ref()
            .and_then(|record| record.pointer("/final_summary/summary"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|summary| !summary.is_empty())
            .map(|summary| tool_text::head(summary, tool_text::TEXT_LIMIT).text);
        let failure = record
            .as_ref()
            .and_then(|record| record.get("latest_failure"))
            .filter(|failure| !failure.is_null())
            .map(|failure| match failure.as_str() {
                Some(text) => text.to_owned(),
                None => failure.to_string(),
            })
            .or_else(|| text(item.get("failureReason")).map(str::to_owned))
            .map(|failure| tool_text::truncate_line(&failure, 512));
        Some(Self {
            run_id,
            name: tool_text::truncate_line(name, 240),
            children,
            summary,
            failure,
            paused: item.get("paused").and_then(Value::as_bool) == Some(true),
        })
    }

    /// Its row in the transcript: each agent and its state, then the result.
    pub(crate) fn detail(&self) -> ToolDetail {
        let mut lines: Vec<String> = self
            .children
            .iter()
            .map(|child| {
                let mut line = format!("{}: {}", child.label, child.state);
                if let Some(ms) = child.duration_ms {
                    line.push_str(&format!(" · {:.1} s", ms as f64 / 1000.0));
                }
                if let Some(tokens) = child.tokens {
                    line.push_str(&format!(" · {tokens} tokens"));
                }
                line
            })
            .collect();
        if self.paused {
            lines.insert(0, "Paused".to_owned());
        }
        if let Some(summary) = &self.summary {
            if !lines.is_empty() {
                lines.push(String::new());
            }
            lines.push(summary.clone());
        }
        if let Some(failure) = &self.failure {
            lines.push(failure.clone());
        }
        ToolDetail::Text {
            input: None,
            output: (!lines.is_empty()).then(|| ToolText {
                text: lines.join("\n"),
                output_readable: false,
                omitted_bytes: None,
            }),
            images: None,
        }
    }

    /// Tokens its agents used, as far as reported.
    pub(crate) fn tokens(&self) -> Option<u64> {
        self.children
            .iter()
            .filter_map(|child| child.tokens)
            .reduce(|a, b| a + b)
    }
}

/// A `subagent` item's row (SS4.5.7): who it is, and what it returned.
pub(crate) fn subagent_view(item: &Value) -> (String, ToolDetail) {
    let text = |key: &str| {
        item.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
    };
    let who = text("role")
        .or_else(|| text("agentPath"))
        .unwrap_or("subagent");
    let title = match text("objective").and_then(|objective| objective.lines().next()) {
        Some(objective) => tool_text::truncate_line(&format!("{who}: {objective}"), 240),
        None => tool_text::truncate_line(who, 240),
    };
    let result = item.get("result");
    let answer = result
        .and_then(|result| result.get("text").or_else(|| result.get("summary")))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|answer| !answer.is_empty())
        .or_else(|| text("failureReason"));
    (
        title,
        ToolDetail::Text {
            input: text("objective")
                .map(|objective| tool_text::head(objective, tool_text::TEXT_LIMIT)),
            output: answer
                .map(|answer| tool_text::head_and_tail(answer, tool_text::COMMAND_OUTPUT_LIMIT)),
            images: None,
        },
    )
}

/// The JSON of a `<workflow-launch-reconciled>` record.
fn reconciled(message: &str) -> Option<Value> {
    let start =
        message.find("<workflow-launch-reconciled>")? + "<workflow-launch-reconciled>".len();
    let end = message[start..].find("</workflow-launch-reconciled>")? + start;
    serde_json::from_str(&message[start..end]).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The item Muse Code 1.3.0 sent on 2026-09-26 when asked for one
    /// subagent: running, then completed with its reconciled summary.
    fn item(revision: u64, status: &str, children: Value, message: Option<&str>) -> Value {
        let mut item = json!({"children": children, "entryId": "generated.model-chosen",
            "fallbackText": "Workflow: model-chosen generated workflow",
            "itemId": "8f191578", "kind": "workflow", "revision": revision,
            "scriptId": "generated.workflow.generated.model-chosen", "status": status,
            "triggerSource": "guidanceAuto", "turnId": "01a0db61-87c1",
            "workflowRunId": "workflow-run-model-tool-call_01a0db61"});
        if let Some(message) = message {
            item["message"] = json!(message);
        }
        item
    }

    #[test]
    fn only_a_resume_reconciler_counts_as_one() {
        let run = "workflow-run-model-tool-call_01a0db61";
        let reconciler = json!({"itemId": "w2", "kind": "workflow", "revision": 2,
            "status": "completed", "workflowRunId": run, "resumeFromRunId": run, "children": []});
        assert!(is_reconciler(&reconciler));
        // Another run's resume, still running, carrying children, or
        // missing the children member: ordinary items, not routing.
        for change in [
            json!({"resumeFromRunId": "another-run"}),
            json!({"status": "inProgress"}),
            json!({"children": [{"attempt": 2}]}),
        ] {
            let mut other = reconciler.clone();
            for (key, value) in change.as_object().unwrap() {
                other[key] = value.clone();
            }
            assert!(!is_reconciler(&other), "{other}");
        }
        let mut keyless = reconciler.clone();
        keyless.as_object_mut().unwrap().remove("children");
        assert!(!is_reconciler(&keyless));
    }

    #[test]
    fn a_workflow_names_its_run_and_each_agents_state() {
        let running = Workflow::read(&item(
            3,
            "inProgress",
            json!([{"attempt": 1, "childId": "01a0db61-91d4", "status": "started"}]),
            None,
        ))
        .unwrap();
        assert_eq!(running.run_id, "workflow-run-model-tool-call_01a0db61");
        assert_eq!(running.name, "model-chosen generated workflow");
        assert_eq!(running.children.len(), 1);
        assert_eq!(running.children[0].state, "running");
        assert_eq!(running.children[0].label, "agent 1");
        assert_eq!(running.summary, None);
        assert!(!running.paused);

        let message = "<workflow-launch-reconciled>{\"agents_activity\":[{\"agent\":\"01a0db61-91d4\",\"duration_ms\":1879,\"tool_calls\":0}],\"final_summary\":{\"status\":\"completed\",\"summary\":\"PONG\"},\"latest_failure\":null}</workflow-launch-reconciled>";
        let done = Workflow::read(&item(
            7,
            "completed",
            json!([{"attempt": 1, "childId": "01a0db61-91d4", "durationMs": 1879,
                "status": "terminal", "terminal": "completed",
                "usage": {"inputTokens": 9857, "outputTokens": 84}}]),
            Some(message),
        ))
        .unwrap();
        assert_eq!(done.summary.as_deref(), Some("PONG"));
        assert_eq!(done.failure, None);
        assert_eq!(done.children[0].state, "completed");
        assert_eq!(done.tokens(), Some(9941));
        let ToolDetail::Text {
            output: Some(output),
            ..
        } = done.detail()
        else {
            panic!("a text row");
        };
        assert_eq!(
            output.text,
            "agent 1: completed · 1.9 s · 9941 tokens\n\nPONG"
        );
    }

    /// SS4.5.7's fields; Muse Code 1.3.0 ran the one subagent asked for
    /// through a workflow instead, so this shape is the schema's.
    #[test]
    fn a_subagent_row_names_its_role_and_objective_and_shows_its_result() {
        let (title, detail) = subagent_view(&json!({"kind": "subagent", "itemId": "s1",
            "role": "explorer", "objective": "Find the parser\nand report", "status": "completed",
            "result": {"summary": "Found it", "text": "src/parser.rs", "artifactRefs": [], "evidenceRefs": []}}));
        assert_eq!(title, "explorer: Find the parser");
        let ToolDetail::Text { input, output, .. } = detail else {
            panic!("a text row");
        };
        assert_eq!(input.unwrap().text, "Find the parser\nand report");
        assert_eq!(output.unwrap().text, "src/parser.rs");
        let (title, detail) = subagent_view(&json!({"kind": "subagent", "status": "failed",
            "failureReason": "cancelled by owner"}));
        assert_eq!(title, "subagent");
        let ToolDetail::Text { output, .. } = detail else {
            panic!("a text row");
        };
        assert_eq!(output.unwrap().text, "cancelled by owner");
    }

    /// The fold Muse Code 1.4.4 sends for `workflow/pause`:
    /// the item stays `inProgress` with `paused`, its child cancelled.
    #[test]
    fn a_paused_workflow_says_so_first() {
        let mut held = item(
            5,
            "inProgress",
            json!([{"attempt": 1, "childId": "01a0db61-91d4", "status": "terminal",
                "terminal": "cancelled"}]),
            None,
        );
        held["paused"] = json!(true);
        let workflow = Workflow::read(&held).unwrap();
        assert!(workflow.paused);
        let ToolDetail::Text {
            output: Some(output),
            ..
        } = workflow.detail()
        else {
            panic!("a text row");
        };
        assert_eq!(output.text, "Paused\nagent 1: cancelled");
    }

    /// What `workflow/childControl` names, from the 1.4.4 folds measured
    /// on 2026-10-11: a retry names the single live child at its latest
    /// attempt; a folded `usage` entry is not live, two children are not
    /// one target, and a terminal child is past retrying.
    #[test]
    fn a_retry_names_the_single_live_child_at_its_latest_attempt() {
        let live = Workflow::read(&item(
            3,
            "inProgress",
            json!([
                {"attempt": 1, "childId": "c1", "status": "usage",
                 "usage": {"inputTokens": 10, "outputTokens": 1}},
                {"attempt": 2, "childId": "c1", "status": "started"},
            ]),
            None,
        ))
        .unwrap();
        assert!(!live.children[0].live);
        assert!(live.children[1].live);
        assert_eq!(retry_target(&live.children), Some(("c1", 2)));
        let scheduled = Workflow::read(&item(
            2,
            "inProgress",
            json!([{"attempt": 1, "childId": "c1", "status": "scheduled"}]),
            None,
        ))
        .unwrap();
        assert_eq!(retry_target(&scheduled.children), Some(("c1", 1)));
        let ended = Workflow::read(&item(
            7,
            "completed",
            json!([{"attempt": 2, "childId": "c1", "status": "terminal",
                "terminal": "completed"}]),
            None,
        ))
        .unwrap();
        assert_eq!(retry_target(&ended.children), None);
        let two = Workflow::read(&item(
            3,
            "inProgress",
            json!([
                {"attempt": 1, "childId": "c1", "status": "started"},
                {"attempt": 1, "childId": "c2", "status": "started"},
            ]),
            None,
        ))
        .unwrap();
        assert_eq!(retry_target(&two.children), None);
        let anonymous = Workflow::read(&item(
            3,
            "inProgress",
            json!([{"attempt": 1, "status": "started"}]),
            None,
        ))
        .unwrap();
        assert_eq!(retry_target(&anonymous.children), None);
    }

    #[test]
    fn a_workflow_without_a_run_id_is_not_one_and_other_items_are_not() {
        let mut no_run = item(1, "inProgress", json!([]), None);
        no_run["workflowRunId"] = json!("");
        assert!(Workflow::read(&no_run).is_none());
        assert!(Workflow::read(&json!({"kind": "toolCall", "workflowRunId": "x"})).is_none());
        let failed = Workflow::read(&item(
            4,
            "failed",
            json!([]),
            Some("<workflow-launch-reconciled>{\"final_summary\":null,\"latest_failure\":\"child crashed\"}</workflow-launch-reconciled>"),
        ))
        .unwrap();
        assert_eq!(failed.failure.as_deref(), Some("child crashed"));
    }
}
