//! Native v2 activity evidence, scoped to this parent and bounded. Metadata
//! ownership is verified by the caller before these display fields are used.
use serde_json::Value;
use std::collections::HashMap;
use synchord_protocol::SubagentSummary;

#[derive(Default)]
pub(in crate::codex_session) struct Models(HashMap<String, (Option<String>, Option<String>)>);

impl Models {
    pub(in crate::codex_session) fn observe(&mut self, item: &Value) {
        let Some(child) = item["agentThreadId"].as_str() else {
            return;
        };
        if crate::native_history::validate_opaque(child, "child thread id", 256).is_err() {
            return;
        }
        let label = |key| {
            item.get(key)
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(|s| super::projection::clip(s, 512).0)
        };
        let model = label("model");
        let effort = label("reasoningEffort");
        if model.is_none() && effort.is_none() {
            return;
        }
        if self.0.len() >= 64 && !self.0.contains_key(child) {
            self.0.clear();
        }
        // Only update what this native activity reports, never a parent value.
        let observed = self.0.entry(child.into()).or_default();
        if model.is_some() {
            if observed.0 != model {
                observed.1 = None;
            }
            observed.0 = model;
        }
        if effort.is_some() {
            observed.1 = effort;
        }
    }

    pub(in crate::codex_session) fn fill(&self, row: &mut SubagentSummary) {
        if let Some((model, effort)) = self.0.get(&row.id) {
            if model.is_some() {
                if row.model.as_ref() != model.as_ref() {
                    row.reasoning_effort = None;
                }
                row.model.clone_from(model);
            }
            if effort.is_some() {
                row.reasoning_effort.clone_from(effort);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn row(model: Option<&str>) -> SubagentSummary {
        super::super::projection::summary(&json!({"id":"child", "parentThreadId":"root",
            "source":{"subAgent":{"thread_spawn":{"parent_thread_id":"root"}}},
            "model":model,"reasoningEffort":"old-metadata-effort"}))
        .unwrap()
    }
    #[test]
    fn native_activity_updates_the_owned_row_without_borrowing_another_models_effort() {
        let mut observed = Models::default();
        observed.observe(
            &json!({"agentThreadId":"child","model":"actual-child","reasoningEffort":"low"}),
        );
        let mut child = row(Some("cached-metadata-model"));
        observed.fill(&mut child);
        assert_eq!(child.model.as_deref(), Some("actual-child"));
        assert_eq!(child.reasoning_effort.as_deref(), Some("low"));
        observed.observe(&json!({"agentThreadId":"child","model":"new-child-model"}));
        observed.fill(&mut child);
        assert_eq!(child.model.as_deref(), Some("new-child-model"));
        assert!(child.reasoning_effort.is_none());
        observed.observe(&json!({"agentThreadId":"foreign","model":"FOREIGN"}));
        observed.fill(&mut child);
        assert_eq!(child.model.as_deref(), Some("new-child-model"));
    }
}
