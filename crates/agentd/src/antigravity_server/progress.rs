//! Antigravity's own progress list and focus line, shown as the turn's plan
//! rather than as steps of their own.
//!
//! Measured on language server 2.34.0 (one cascade on Gemini 3.8
//! Flash Low in the isolated signed-in home): `update_steps` carries the
//! whole ordered list -- at most 12 steps, each a short imperative title and
//! one of `pending`, `in_progress`, `done`, `skipped`, `failed` -- and
//! replaces any earlier one; `update_focus` carries a short phrase of what the
//! model is doing now. Both come as generic steps whose result is only "OK",
//! and the server marks both hidden (`stepRenderInfo.hidden`): its own
//! interface draws them as a checklist and a status line, never as steps. The
//! model calls them as it starts and finishes each step, so shown as tool
//! rows they outnumbered the work.

use serde_json::Value;
use synchord_protocol::{PlanEntry, PlanEntryStatus, SessionEventKind};

/// The tool that sets the whole progress list.
pub(crate) const STEPS: &str = "update_steps";
/// The tool that says what the model is doing now.
pub(crate) const FOCUS: &str = "update_focus";

/// The server's own bound, and the length a title or focus line is kept to.
const MAX_STEPS: usize = 12;
const MAX_TEXT: usize = 512;

/// What one of the two calls says: the list it sets, or the line it gives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Progress {
    Steps(Vec<PlanEntry>),
    Focus(String),
}

/// Whether a tool of this name is one of the two.
pub(crate) fn is_progress(name: &str) -> bool {
    name == STEPS || name == FOCUS
}

/// What a call of `name` with `arguments` says; `None` for any other tool,
/// and for arguments not (yet) whole -- a step still being written.
/// `steps` is a list in the call's own arguments and a JSON string in the
/// generic step's `args`; both are read.
pub(crate) fn read(name: &str, arguments: &Value) -> Option<Progress> {
    match name {
        STEPS => {
            let parsed;
            let steps = match &arguments["steps"] {
                Value::Array(steps) => steps,
                Value::String(text) => {
                    parsed = serde_json::from_str::<Value>(text).ok()?;
                    parsed.as_array()?
                }
                _ => return None,
            };
            let entries = steps
                .iter()
                .take(MAX_STEPS)
                .filter_map(|step| {
                    let title = step["title"].as_str()?.trim();
                    (!title.is_empty()).then(|| PlanEntry {
                        content: title.chars().take(MAX_TEXT).collect(),
                        status: status(step["status"].as_str().unwrap_or("")),
                    })
                })
                .collect();
            Some(Progress::Steps(entries))
        }
        FOCUS => arguments["focus"]
            .as_str()
            .map(str::trim)
            .filter(|focus| !focus.is_empty())
            .map(|focus| Progress::Focus(focus.chars().take(MAX_TEXT).collect())),
        _ => None,
    }
}

/// A step's status; one this version does not name reads as not yet done.
fn status(value: &str) -> PlanEntryStatus {
    match value {
        "in_progress" => PlanEntryStatus::InProgress,
        "done" => PlanEntryStatus::Completed,
        "skipped" => PlanEntryStatus::Cancelled,
        "failed" => PlanEntryStatus::Failed,
        _ => PlanEntryStatus::Pending,
    }
}

/// A turn's plan as the two calls build it: the latest list, with the latest
/// focus line above it while a step is in progress.
#[derive(Default)]
pub(crate) struct Plan {
    steps: Option<Vec<PlanEntry>>,
    focus: Option<String>,
    shown: Option<(Vec<PlanEntry>, Option<String>)>,
}

impl Plan {
    /// The plan to show after `progress`, when it changed what is shown. A
    /// focus line before any list shows nothing: a plan of no steps.
    pub(crate) fn take(&mut self, progress: Progress) -> Option<SessionEventKind> {
        match progress {
            Progress::Steps(entries) => self.steps = Some(entries),
            Progress::Focus(focus) => self.focus = Some(focus),
        }
        let entries = self.steps.clone()?;
        let explanation = self.focus.clone().filter(|_| {
            entries
                .iter()
                .any(|entry| entry.status == PlanEntryStatus::InProgress)
        });
        let shown = (entries, explanation);
        if self.shown.as_ref() == Some(&shown) {
            return None;
        }
        self.shown = Some(shown.clone());
        Some(SessionEventKind::PlanUpdated {
            entries: shown.0,
            explanation: shown.1,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry(content: &str, status: PlanEntryStatus) -> PlanEntry {
        PlanEntry {
            content: content.into(),
            status,
        }
    }

    #[test]
    fn the_list_reads_from_either_shape_and_each_status_has_its_own() {
        let list = json!([
            {"status": "done", "title": "Read a.txt"},
            {"status": "in_progress", "title": " Read b.txt "},
            {"status": "skipped", "title": "Ask the user"},
            {"status": "failed", "title": "Run the tests"},
            {"status": "blocked", "title": "Ship it"},
            {"status": "pending", "title": "  "}
        ]);
        let expected = Progress::Steps(vec![
            entry("Read a.txt", PlanEntryStatus::Completed),
            entry("Read b.txt", PlanEntryStatus::InProgress),
            entry("Ask the user", PlanEntryStatus::Cancelled),
            entry("Run the tests", PlanEntryStatus::Failed),
            entry("Ship it", PlanEntryStatus::Pending),
        ]);
        assert_eq!(read(STEPS, &json!({"steps": list})), Some(expected.clone()));
        assert_eq!(
            read(STEPS, &json!({"steps": list.to_string()})),
            Some(expected)
        );
        // Still being written, or another tool: nothing said.
        assert_eq!(read(STEPS, &json!({"steps": "[{\"status\":"})), None);
        assert_eq!(read(STEPS, &Value::Null), None);
        assert_eq!(read("read_file", &json!({"steps": []})), None);
        assert_eq!(
            read(FOCUS, &json!({"focus": " Reading a.txt "})),
            Some(Progress::Focus("Reading a.txt".into()))
        );
        assert_eq!(read(FOCUS, &json!({"focus": ""})), None);
    }

    #[test]
    fn the_plan_shows_the_latest_list_and_the_focus_while_a_step_runs() {
        let mut plan = Plan::default();
        // A focus before any list shows nothing yet.
        assert_eq!(plan.take(Progress::Focus("Looking around".into())), None);
        let running = vec![
            entry("Read a.txt", PlanEntryStatus::InProgress),
            entry("Reply", PlanEntryStatus::Pending),
        ];
        assert_eq!(
            plan.take(Progress::Steps(running.clone())),
            Some(SessionEventKind::PlanUpdated {
                entries: running.clone(),
                explanation: Some("Looking around".into()),
            })
        );
        // The same again is not said twice.
        assert_eq!(plan.take(Progress::Steps(running.clone())), None);
        assert_eq!(
            plan.take(Progress::Focus("Reading a.txt".into())),
            Some(SessionEventKind::PlanUpdated {
                entries: running,
                explanation: Some("Reading a.txt".into()),
            })
        );
        // Every step finished: the focus line goes with the work.
        let finished = vec![
            entry("Read a.txt", PlanEntryStatus::Completed),
            entry("Reply", PlanEntryStatus::Completed),
        ];
        assert_eq!(
            plan.take(Progress::Steps(finished.clone())),
            Some(SessionEventKind::PlanUpdated {
                entries: finished,
                explanation: None,
            })
        );
        assert_eq!(plan.take(Progress::Focus("Replying".into())), None);
    }
}
