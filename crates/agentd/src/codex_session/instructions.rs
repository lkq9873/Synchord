use super::*;

pub(super) fn set(params: &mut Value, instructions: Option<&str>) {
    if let Some(instructions) = instructions {
        params["developerInstructions"] = json!(instructions);
    }
}

pub(super) fn for_side(prompt: Option<&str>, boundary: &str) -> Arc<str> {
    match prompt {
        Some(prompt) => format!("{prompt}\n\n{boundary}").into(),
        None => boundary.into(),
    }
}

impl CodexSession {
    pub(super) fn saved_prompt(&self, id: &SessionId) -> Result<Option<String>, String> {
        let (journal, source) = match &self.event_journal {
            side::Events::Durable(journal) => (journal, id),
            side::Events::Attached { journal, parent } => (journal, &parent.session_id),
            side::Events::Temporary(_) => return Ok(None),
        };
        crate::session_tool_restrictions::read_launch_options(
            journal.root(),
            source,
            AgentKind::Codex,
        )
        .map(|options| options.append_system_prompt)
    }
}
