//! Claude Code's own agents and styles. Native shapes stay inside the adapter.
use serde_json::{Value, json};
use synchord_protocol::{
    SessionConfigChangeBehavior, SessionConfigChoice, SessionConfigOption, SessionConfigValue,
    SessionSnapshot, SessionStartChoices,
};

#[derive(Clone, Default)]
pub(crate) struct Choices {
    agents: Vec<SessionConfigChoice>,
    styles: Vec<SessionConfigChoice>,
    pub(crate) variant: String,
    pub(crate) style: Option<String>,
}
fn name(value: &str, empty: bool) -> bool {
    (empty || !value.is_empty())
        && value.len() <= 256
        && value.trim() == value
        && !value.starts_with('-')
        && !value.chars().any(char::is_control)
}
pub(crate) fn initial(
    explicit: Option<SessionStartChoices>,
    snapshot: Option<&SessionSnapshot>,
) -> Result<SessionStartChoices, String> {
    let saved = |id: &str| {
        snapshot
            .and_then(|s| s.config_options.iter().find(|o| o.id == id))
            .and_then(|o| match &o.current_value {
                SessionConfigValue::String(v) => Some(v.clone()),
                _ => None,
            })
    };
    let explicit = explicit.unwrap_or_default();
    let selected = SessionStartChoices {
        agent_variant: explicit.agent_variant.or_else(|| saved("agent_variant")),
        output_style: explicit.output_style.or_else(|| saved("output_style")),
        // Read with the effort, where a saved one is told from one asked for now.
        ultracode: explicit.ultracode,
        ..Default::default()
    };
    if selected
        .agent_variant
        .as_ref()
        .is_some_and(|v| !name(v, true))
        || selected
            .output_style
            .as_ref()
            .is_some_and(|v| !name(v, false))
    {
        return Err("Claude Code start choice has an invalid name".into());
    }
    Ok(selected)
}
impl Choices {
    pub(crate) fn reported(value: &Value, selected: &SessionStartChoices) -> Result<Self, String> {
        if value["agents"]
            .as_array()
            .is_some_and(|rows| rows.len() > 128)
            || value["available_output_styles"]
                .as_array()
                .is_some_and(|rows| rows.len() > 128)
        {
            return Err("Claude Code start catalog exceeds 128 choices per option".into());
        }
        let mut agents = Vec::new();
        let mut styles = Vec::new();
        for row in value["agents"].as_array().into_iter().flatten() {
            let Some(id) = row["name"].as_str().filter(|id| name(id, false)) else {
                continue;
            };
            if agents.iter().any(|c: &SessionConfigChoice| c.value == id) {
                continue;
            }
            let description = row["description"]
                .as_str()
                .map(|s| s.chars().take(512).collect());
            agents.push(SessionConfigChoice {
                value: id.into(),
                name: id.into(),
                description,
            });
        }
        for id in value["available_output_styles"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|id| name(id, false))
        {
            if !styles.iter().any(|c: &SessionConfigChoice| c.value == id) {
                styles.push(SessionConfigChoice {
                    value: id.into(),
                    name: if id == "default" {
                        "Default".into()
                    } else {
                        id.into()
                    },
                    description: None,
                });
            }
        }
        let variant = selected.agent_variant.clone().unwrap_or_default();
        if !variant.is_empty() && !agents.iter().any(|c| c.value == variant) {
            return Err(format!("Claude Code does not list agent {variant}"));
        }
        let style = value["output_style"]
            .as_str()
            .filter(|s| styles.iter().any(|c| c.value == *s))
            .map(str::to_owned);
        if let Some(requested) = &selected.output_style
            && (style.as_ref() != Some(requested) || !styles.iter().any(|c| &c.value == requested))
        {
            return Err(format!(
                "Claude Code did not apply output style {requested}"
            ));
        }
        Ok(Self {
            agents,
            styles,
            variant,
            style,
        })
    }
    pub(crate) fn validate_style(&self, value: &str) -> Result<(), String> {
        if self.styles.iter().any(|c| c.value == value) {
            Ok(())
        } else {
            Err(format!("Claude Code does not list output style {value}"))
        }
    }
    pub(crate) fn canonical_style(&self, value: &str) -> Result<String, String> {
        if !name(value, false) {
            return Err("Invalid output style name".into());
        }
        if self.styles.iter().any(|c| c.value == value) {
            return Ok(value.into());
        }
        let lower = value.to_lowercase();
        let candidates: Vec<_> = self
            .styles
            .iter()
            .filter(|c| c.value.to_lowercase() == lower)
            .collect();
        if candidates.len() == 1 {
            Ok(candidates[0].value.clone())
        } else {
            Err(format!(
                "Claude Code does not list an unambiguous output style {value}"
            ))
        }
    }
    pub(super) fn route_commands(&self, commands: &mut [synchord_protocol::SessionCommand]) {
        if self.style.is_some() {
            for command in commands.iter_mut().filter(|c| c.name == "output-style") {
                command.action = synchord_protocol::SessionCommandAction::SetConfigOption {
                    config_id: "output_style".into(),
                };
                command.description = "Set the output style for this conversation".into();
            }
        }
    }
    pub(crate) fn options(&self) -> Vec<SessionConfigOption> {
        let mut options = Vec::new();
        if !self.agents.is_empty() {
            let mut choices = vec![SessionConfigChoice {
                value: String::new(),
                name: "Default".into(),
                description: Some("Use Claude Code's configured agent.".into()),
            }];
            choices.extend(self.agents.clone());
            options.push(SessionConfigOption {
                id: "agent_variant".into(),
                name: "Agent".into(),
                description: Some("Choose the agent for a new conversation.".into()),
                category: Some("behavior".into()),
                current_value: SessionConfigValue::String(self.variant.clone()),
                choices,
                change_behavior: SessionConfigChangeBehavior::NewSession,
            });
        }
        if let Some(style) = &self.style {
            options.push(SessionConfigOption {
                id: "output_style".into(),
                name: "Output style".into(),
                description: Some(
                    "Change how Claude Code responds, starting with the next message.".into(),
                ),
                category: Some("behavior".into()),
                current_value: SessionConfigValue::String(style.clone()),
                choices: self.styles.clone(),
                change_behavior: SessionConfigChangeBehavior::Live,
            });
        }
        options
    }
}

/// Workspace discovery only: no model input, hooks, tools or MCP servers.
pub(crate) async fn catalog(
    workspace: &std::path::Path,
) -> Result<Vec<SessionConfigOption>, String> {
    use std::{process::Stdio, time::Duration};
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        process::Command,
        time::timeout,
    };
    static WORKERS: std::sync::LazyLock<tokio::sync::Semaphore> =
        std::sync::LazyLock::new(|| tokio::sync::Semaphore::new(2));
    let _permit = WORKERS
        .try_acquire()
        .map_err(|_| "Claude Code start-options query is busy; retry shortly")?;
    let launch = crate::agent_registry::launch_for(synchord_protocol::AgentKind::Claude);
    let mut command = Command::new(&launch.command);
    command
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
            "{\"mcpServers\":{}}",
            "--settings",
            "{\"disableAllHooks\":true}",
        ])
        .env("DISABLE_AUTOUPDATER", "1")
        .current_dir(workspace)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = crate::process_tree::ProcessTree::spawn(&mut command)
        .map_err(|e| format!("Cannot inspect Claude Code start options: {e}"))?;
    let mut stdin = child.stdin().ok_or("Claude Code has no input pipe")?;
    let stdout = child.stdout().ok_or("Claude Code has no output pipe")?;
    let result=timeout(Duration::from_secs(8),async {
        let request=json!({"type":"control_request","request_id":"synchord-start-options","request":{"subtype":"initialize"}});
        stdin.write_all(format!("{request}\n").as_bytes()).await.map_err(|e|e.to_string())?;
        let mut reader=BufReader::new(stdout);let mut total=0usize;
        loop {
            let mut line=Vec::new();
            loop {
                let buffer=reader.fill_buf().await.map_err(|e|e.to_string())?;
                if buffer.is_empty() {return Err("Claude Code ended before reporting its start options".to_owned());}
                let take=buffer.iter().position(|b|*b==b'\n').map_or(buffer.len(),|at|at+1);
                let done=buffer[take-1]==b'\n';total+=take;
                if total>4*1024*1024 {return Err("Claude Code start options exceed 4 MiB".into());}
                line.extend_from_slice(&buffer[..take]);reader.consume(take);
                if done {break;}
            }
            let frame:Value=serde_json::from_slice(&line).map_err(|_|"Claude Code returned invalid start options".to_owned())?;
            if frame["type"]=="control_response" && frame["response"]["request_id"]=="synchord-start-options" {
                if frame["response"]["subtype"]!="success" {return Err("Claude Code refused its start-options query".into());}
                return Choices::reported(&frame["response"]["response"],&SessionStartChoices::default()).map(|c|c.options());
            }
        }
    }).await.unwrap_or_else(|_|Err("Claude Code start-options query timed out".into()));
    let _ = stdin.shutdown().await;
    drop(stdin);
    if timeout(Duration::from_secs(2), child.wait()).await.is_err() {
        child.start_kill();
        let _ = timeout(Duration::from_secs(2), child.wait()).await;
    }
    result
}

fn effective_style(settings: &Value) -> Option<String> {
    let effective = settings.get("effective")?.as_object()?;
    match effective.get("outputStyle") {
        None | Some(Value::Null) => Some("default".into()),
        Some(Value::String(value)) => Some(value.clone()),
        _ => None,
    }
}

impl super::ClaudeSession {
    pub(super) async fn current_options(&self) -> Result<Vec<SessionConfigOption>, String> {
        let models = self.models.lock().await.clone();
        let model = self.model.lock().await.clone();
        let effort = self.effort.lock().await.clone();
        let ultracode = *self.ultracode.lock().await;
        let permission = self.permission_mode.lock().await.clone();
        let mut options = super::with_fast(
            super::claude_config_options(
                &models,
                &model,
                effort.as_deref(),
                ultracode,
                &permission,
            ),
            self.fast.lock().await.clone(),
        )?;
        options.extend(self.conversation_choices.lock().await.options());
        let advisors = self.advisors.lock().await.clone();
        if !advisors.is_empty() {
            let advisor = self.advisor.lock().await.clone();
            options.push(super::advisor::option(
                &advisors,
                &models,
                advisor.as_deref(),
            ));
        }
        if self
            .knows_compact_window
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            options.push(super::autocompact::option(
                &model,
                *self.compact_window.lock().await,
            ));
        }
        let fallback = self.fallback.lock().await.clone();
        options.extend(super::fallback::option(
            &models,
            &model,
            fallback.as_deref(),
        ));
        options.extend(self.plugin_dir.as_deref().map(super::plugin_dir::option));
        Ok(options)
    }
    pub(super) async fn publish_options(&self) -> Result<Vec<SessionConfigOption>, String> {
        let options = self.current_options().await?;
        self.emit(
            None,
            synchord_protocol::SessionEventKind::ConfigOptionsChanged {
                config_options: options.clone(),
            },
        )
        .await;
        Ok(options)
    }
    /// The native setter replaces its entire flag layer. Keep unrelated
    /// session choices and the read-only run's hooks guard across each patch.
    pub(super) async fn apply_flag_patch(
        &self,
        patch: Value,
        remove: &[&str],
    ) -> Result<Value, String> {
        let mut current = self.flag_settings.lock().await;
        let settings = merged_settings(&current, patch, remove)?;
        let reply = self
            .call_control(json!({"subtype":"apply_flag_settings","settings":settings}))
            .await?;
        *current = settings;
        Ok(reply)
    }
    pub(super) async fn set_output_style(
        &self,
        value: String,
    ) -> Result<Vec<SessionConfigOption>, Box<dyn std::error::Error + Send + Sync>> {
        let value = self
            .conversation_choices
            .lock()
            .await
            .canonical_style(&value)?;
        let previous = self.flag_settings.lock().await.get("outputStyle").cloned();
        let change = self
            .apply_flag_patch(json!({"outputStyle":value}), &[])
            .await;
        let read = self.call_control(json!({"subtype":"get_settings"})).await;
        let actual = read.as_ref().ok().and_then(effective_style);
        if change.is_err() || actual.as_ref() != Some(&value) {
            // Undo only this choice, retaining any concurrent effort/fast edit.
            match previous {
                Some(previous) => {
                    let _ = self
                        .apply_flag_patch(json!({"outputStyle":previous}), &[])
                        .await;
                }
                None => {
                    let _ = self.apply_flag_patch(json!({}), &["outputStyle"]).await;
                }
            }
            let confirmed = self
                .call_control(json!({"subtype":"get_settings"}))
                .await
                .ok()
                .and_then(|v| effective_style(&v));
            let mut choices = self.conversation_choices.lock().await;
            choices.style = confirmed.filter(|v| choices.validate_style(v).is_ok());
            drop(choices);
            let _ = self.publish_options().await;
            let cause = change
                .err()
                .unwrap_or_else(|| "native readback did not confirm the change".into());
            return Err(format!("Claude Code output style change failed: {cause}; reopen the conversation if its current style is unavailable.").into());
        }
        self.conversation_choices.lock().await.style = Some(value);
        Ok(self.publish_options().await?)
    }
}

fn merged_settings(current: &Value, patch: Value, remove: &[&str]) -> Result<Value, String> {
    let mut next = current.as_object().cloned().unwrap_or_default();
    let patch = patch
        .as_object()
        .ok_or("Claude Code flag patch is not an object")?;
    for key in remove {
        next.remove(*key);
    }
    next.extend(patch.clone());
    Ok(Value::Object(next))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn flag_replacement_keeps_the_read_only_guard_style_and_other_controls() {
        let launch = json!({"disableAllHooks":true,"outputStyle":"Concise","permissions":{"additionalDirectories":["/owned/extra"]}});
        let ultracode =
            merged_settings(&launch, super::super::ultracode_settings(true), &[]).unwrap();
        let fast = merged_settings(&ultracode, json!({"fastMode":true}), &[]).unwrap();
        let live = merged_settings(&fast, json!({"outputStyle":"Owned"}), &[]).unwrap();
        // An effort leaves Ultracode as it was: the layer carries it to every patch.
        let low = merged_settings(&live, super::super::effort_settings(Some("low")), &[]).unwrap();
        assert_eq!(
            low,
            json!({"disableAllHooks":true,"outputStyle":"Owned","fastMode":true,"ultracode":true,"enableWorkflows":true,"effortLevel":"low","permissions":{"additionalDirectories":["/owned/extra"]}})
        );
        let off = merged_settings(&low, super::super::ultracode_settings(false), &[]).unwrap();
        let restore = merged_settings(&off, json!({}), &["outputStyle"]).unwrap();
        assert_eq!(
            restore,
            json!({"disableAllHooks":true,"fastMode":true,"ultracode":false,"enableWorkflows":null,"effortLevel":"low","permissions":{"additionalDirectories":["/owned/extra"]}})
        );
    }
    #[test]
    fn only_reported_unambiguous_styles_are_accepted_and_absent_readback_is_unknown() {
        let selected = SessionStartChoices::default();
        let choices=Choices::reported(&json!({"available_output_styles":["default","Concise","Owned","owned"],"output_style":"default"}),&selected).unwrap();
        assert_eq!(choices.canonical_style("concise").unwrap(), "Concise");
        assert_eq!(choices.canonical_style("Owned").unwrap(), "Owned");
        assert!(choices.canonical_style("OWNED").is_err());
        assert!(choices.canonical_style("--flag").is_err());
        assert_eq!(
            effective_style(&json!({"effective":{}})),
            Some("default".into())
        );
        assert_eq!(effective_style(&json!({})), None);
        assert_eq!(effective_style(&json!({"effective":null})), None);
        assert!(
            Choices::reported(&json!({"agents":vec![json!({"name":"a"});129]}), &selected).is_err()
        );
    }
}
