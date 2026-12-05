//! Native context readings and conversation compaction for Antigravity's local
//! desktop server (`GetTokenBase`, `GetCascadeTrajectory`, and `/compact`).
use serde_json::{Value, json};
use synchord_protocol::{
    CompactSessionResponse, ContextCategory, ContextChildUsage, ContextCompaction, ContextDetail,
    ContextTokens, SessionContextReading, TurnId, TurnStatus,
};

use super::{
    ServerSession, account, config, offered, policy, resolve_model, shared, standing, trajectory,
};
use crate::skills::{Binding, ResolvedSkill};

/// Exact note rendered by `agy` (`renderStats` at `0x904dee0` / `0x5726532`)
/// when a completed checkpoint is newer than the latest generation.
pub(crate) const ESTIMATED_AFTER_COMPACTION_NOTE: &str =
    "Estimated after compaction · updates next turn";

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ContextReading {
    pub(crate) used_tokens: Option<u64>,
    pub(crate) window_tokens: Option<u64>,
    pub(crate) estimated_after_compaction: bool,
    pub(crate) categories: Vec<ContextCategory>,
    pub(crate) details: Vec<ContextDetail>,
    pub(crate) last_usage: Option<ContextTokens>,
    pub(crate) total_usage: Option<ContextTokens>,
    pub(crate) children: Vec<ContextChildUsage>,
    pub(crate) message_count: Option<u64>,
    pub(crate) tool_call_count: Option<u64>,
    pub(crate) compaction_count: Option<u64>,
    pub(crate) compaction: Option<ContextCompaction>,
    pub(crate) last_checkpoint_index: Option<usize>,
    pub(crate) last_checkpoint_summary: Option<String>,
    pub(crate) compact_supported: bool,
    pub(crate) compact_refusal: Option<String>,
    pub(crate) notes: Vec<String>,
}

impl ServerSession {
    pub(crate) async fn read_context(&self) -> Result<SessionContextReading, String> {
        let _refresh = self.context_refresh.lock().await;
        let stats = self.context_reading().await?;
        let snapshot = self.snapshot().await;
        if stats.estimated_after_compaction {
            let old = self.journal.context().reading().await;
            let new_id = stats.compaction.as_ref().and_then(|c| c.id.as_deref());
            if old
                .compaction
                .as_ref()
                .is_none_or(|c| c.state != "completed" || c.id.as_deref() != new_id)
            {
                self.journal
                    .context()
                    .compacted(snapshot.seq, stats.last_checkpoint_summary.as_deref())
                    .await;
            }
        }
        Ok(self
            .journal
            .context()
            .update(&self.desktop, &snapshot, |r| apply_reading(r, stats))
            .await)
    }

    pub(crate) async fn compact_context(&self) -> Result<CompactSessionResponse, String> {
        let turn = self.compact_conversation(None).await?;
        Ok(CompactSessionResponse {
            session_id: self.snapshot().await.session_id,
            state: "accepted".into(),
            turn_id: Some(turn),
            reason: None,
        })
    }

    pub(super) async fn context_compact_started(&self, turn: &TurnId) {
        let before_tokens = self.journal.context().reading().await.used_tokens;
        self.journal
            .context()
            .update(&self.desktop, &self.snapshot().await, |r| {
                r.compaction = Some(ContextCompaction {
                    id: Some(turn.to_string()),
                    state: "running".into(),
                    trigger: Some("manual".into()),
                    before_tokens: before_tokens.or(r.used_tokens),
                    after_tokens: None,
                    reason: None,
                });
            })
            .await;
    }

    pub(super) async fn observe_compaction_turn(
        &self,
        turn: &TurnId,
        turn_start: u32,
        is_compact: bool,
        stream_checkpoint: Option<(u32, Value)>,
        status: TurnStatus,
        reason: &str,
    ) {
        let _refresh = self.context_refresh.lock().await;
        let snapshot = self.snapshot().await;
        match self.context_reading().await {
            Ok(stats) => {
                let completed_in_turn = stats
                    .last_checkpoint_index
                    .is_some_and(|idx| idx >= turn_start as usize)
                    || stream_checkpoint.as_ref().is_some_and(|(idx, step)| {
                        *idx >= turn_start
                            && step["status"].as_str() == Some("CORTEX_STEP_STATUS_DONE")
                    });
                if completed_in_turn {
                    let summary = stats.last_checkpoint_summary.clone().or_else(|| {
                        stream_checkpoint
                            .as_ref()
                            .and_then(|(_, step)| checkpoint_summary_text(step))
                    });
                    self.journal
                        .context()
                        .compacted(snapshot.seq, summary.as_deref())
                        .await;
                    self.journal
                        .context()
                        .update(&self.desktop, &snapshot, |r| {
                            apply_reading(r, stats);
                            if is_compact
                                && let Some(c) = &mut r.compaction
                                && c.trigger.is_none()
                            {
                                c.trigger = Some("manual".into());
                            }
                        })
                        .await;
                } else if is_compact {
                    let checkpoint_failed_in_turn = stats
                        .compaction
                        .as_ref()
                        .is_some_and(|c| c.state == "failed" || c.state == "cancelled");
                    self.journal
                        .context()
                        .update(&self.desktop, &snapshot, |r| {
                            let prev_before = r
                                .compaction
                                .as_ref()
                                .and_then(|c| c.before_tokens)
                                .or(r.used_tokens);
                            apply_reading(r, stats);
                            if !checkpoint_failed_in_turn {
                                let state = match status {
                                    TurnStatus::Cancelled => "cancelled",
                                    TurnStatus::Failed => "failed",
                                    TurnStatus::Completed | TurnStatus::Running => "noop",
                                };
                                let before = prev_before.or(r.used_tokens);
                                r.compaction = Some(ContextCompaction {
                                    id: Some(turn.to_string()),
                                    state: state.into(),
                                    trigger: Some("manual".into()),
                                    before_tokens: before,
                                    after_tokens: (state == "noop")
                                        .then_some(r.used_tokens.or(before))
                                        .flatten(),
                                    reason: Some(if state == "noop" {
                                        "No checkpoint was produced.".into()
                                    } else {
                                        reason.into()
                                    }),
                                });
                            }
                        })
                        .await;
                }
            }
            Err(_) if is_compact => {
                self.journal
                    .context()
                    .update(&self.desktop, &snapshot, |r| {
                        if let Some(c) = &mut r.compaction
                            && c.state == "running"
                        {
                            c.state = match status {
                                TurnStatus::Cancelled => "cancelled",
                                TurnStatus::Failed => "failed",
                                TurnStatus::Completed | TurnStatus::Running => "unknown",
                            }
                            .into();
                            c.reason = Some(reason.into());
                        }
                    })
                    .await;
            }
            Err(_) => {}
        }
    }

    /// Reads the conversation's native context occupancy and section breakdown
    /// from `GetUserStatus`, `GetTokenBase`, and `GetCascadeTrajectory`.
    pub(crate) async fn context_reading(&self) -> Result<ContextReading, String> {
        if self.closing.load(std::sync::atomic::Ordering::Acquire) {
            return Err("Antigravity conversation is closed".into());
        }
        let client = shared().client().await?;
        let status = offered(&client).await?;
        let label = self.effective_plan_label().await;
        let model = resolve_model(&status, &label)?;
        let workspace = policy::file_uri(self.workspace.as_str())?;
        let token_base_req = json!({
            "cascadeConfig": config(&model),
            "workspaceUris": [workspace.as_str()]
        });
        let (token_base, traj) = tokio::join!(
            client.call("GetTokenBase", &token_base_req),
            trajectory(&client, &self.native_id),
        );
        let traj = traj?;
        let token_base = match token_base {
            Ok(v) => Some(v),
            Err(e) if e.contains("unimplemented") || e.contains("not_found") => None,
            Err(e) => return Err(e),
        };
        let child_ids = self.subagents.lock().await.child_ids();
        let mut children = Vec::new();
        for child_id in child_ids {
            if let Ok(child_traj) = trajectory(&client, &child_id).await {
                children.push((child_id, child_traj));
            }
        }
        let running = self.active.lock().await.is_some() || !super::idle(&traj);
        let side_start = side_start_step(
            &traj,
            self.anchors.lock().await.side_start,
            self.side_parent.is_some(),
        );
        let mut reading = collect_context_stats_from(
            &status,
            &label,
            token_base.as_ref(),
            &traj,
            &children,
            running,
            side_start,
        );
        let mode = self.mode.lock().await.clone();
        note_auto_mode(&mut reading, &mode);
        Ok(reading)
    }

    /// Compacts the conversation via `/compact` (`SendUserCascadeMessage` with
    /// `enable-compact-slash-command` and `checkpointConfig` enabled).
    pub(crate) async fn compact_conversation(
        &self,
        instructions: Option<&str>,
    ) -> Result<TurnId, String> {
        if self.side_parent.is_some() {
            return Err("Side conversations cannot be compacted.".into());
        }
        let client = shared().client().await?;
        let (_, idle) = standing(&client, &self.native_id).await?;
        if !idle || self.active.lock().await.is_some() || self.local_turn.lock().await.is_some() {
            return Err("Stop the running turn before compacting this conversation.".into());
        }
        let traj = trajectory(&client, &self.native_id).await?;
        if !has_user_input(&traj) {
            return Err("Nothing to compact yet.".into());
        }
        let prompt = match instructions.map(str::trim).filter(|s| !s.is_empty()) {
            Some(extra) => format!("/compact {extra}"),
            None => "/compact".to_owned(),
        };
        let skill = self
            .catalog()
            .await
            .ok()
            .and_then(|entries| {
                entries
                    .into_iter()
                    .find(|e| e.skill.entry.invocation.name == "compact")
            })
            .map(|e| e.skill);
        self.start_turn(crate::attachments::NativeTurn {
            display_prompt: prompt.clone(),
            prompt,
            attachments: Vec::new(),
            images: Vec::new(),
            files: Vec::new(),
            skill,
            origin: None,
            allow_commands: true,
            model_for_turn: None,
            team_context: None,
        })
        .await
    }
}

fn apply_reading(r: &mut SessionContextReading, stats: ContextReading) {
    let prev_compaction = r.compaction.clone();
    let prev_used = r.used_tokens;
    r.used_tokens = stats.used_tokens;
    r.window_tokens = stats.window_tokens;
    r.auto_compact_tokens = None;
    r.auto_compact_percent = None;
    r.auto_compact_enabled = None;
    r.categories = stats.categories;
    r.details = stats.details;
    r.last_usage = stats.last_usage;
    r.total_usage = stats.total_usage;
    r.children = stats.children;
    r.message_count = stats.message_count;
    r.tool_call_count = stats.tool_call_count;
    r.compaction_count = stats.compaction_count;
    r.compaction = match stats.compaction {
        Some(mut c) => {
            if c.before_tokens.is_none() {
                c.before_tokens = prev_compaction
                    .as_ref()
                    .and_then(|p| p.before_tokens)
                    .or(prev_used);
            }
            if c.trigger.is_none() {
                c.trigger = prev_compaction.as_ref().and_then(|p| p.trigger.clone());
            }
            Some(c)
        }
        None => prev_compaction,
    };
    if r.compact_refusal.is_none() {
        r.compact_refusal = stats.compact_refusal;
    }
    r.compact_supported = r.compact_refusal.is_none();
    r.notes = stats.notes;
}

/// Whether `prompt` or `selected` invokes `/compact`.
pub(super) fn is_compact_prompt(prompt: &str, selected: Option<&ResolvedSkill>) -> bool {
    if let Some(skill) = selected {
        return matches!(&skill.binding, Binding::Slash { name } if name == "compact");
    }
    let trimmed = prompt.trim();
    trimmed == "/compact" || trimmed.starts_with("/compact ")
}

/// Matches `agy`'s `nothingToCompact` (`0x8be2b60`): returns `true` only when
/// the trajectory contains at least one `CORTEX_STEP_TYPE_USER_INPUT` step.
pub(super) fn has_user_input(trajectory: &Value) -> bool {
    trajectory
        .pointer("/trajectory/steps")
        .and_then(Value::as_array)
        .is_some_and(|steps| {
            steps.iter().any(|step| {
                step["type"].as_str() == Some("CORTEX_STEP_TYPE_USER_INPUT")
                    || step.get("userInput").is_some()
            })
        })
}

fn side_start_step(trajectory: &Value, anchored: Option<u32>, is_side: bool) -> Option<u32> {
    if !is_side {
        return None;
    }
    anchored.or_else(|| {
        let steps = trajectory.pointer("/trajectory/steps")?.as_array()?;
        steps.iter().enumerate().find_map(|(idx, step)| {
            let is_boundary = step
                .pointer("/systemMessage/eventType")
                .and_then(Value::as_str)
                == Some("side_question_boundary")
                || step
                    .pointer("/systemMessage/message")
                    .and_then(Value::as_str)
                    .is_some_and(|msg| {
                        msg.starts_with(
                            "Above is the conversation history from the parent conversation",
                        )
                    });
            is_boundary
                .then(|| u32::try_from(idx.saturating_add(1)).ok())
                .flatten()
        })
    })
}

#[cfg(test)]
pub(crate) fn collect_context_stats(
    status: &Value,
    label: &str,
    token_base: Option<&Value>,
    trajectory: &Value,
    children: &[(String, Value)],
    running: bool,
) -> ContextReading {
    collect_context_stats_from(
        status, label, token_base, trajectory, children, running, None,
    )
}

pub(crate) fn collect_context_stats_from(
    status: &Value,
    label: &str,
    token_base: Option<&Value>,
    trajectory: &Value,
    children: &[(String, Value)],
    running: bool,
    side_start: Option<u32>,
) -> ContextReading {
    let steps = trajectory
        .pointer("/trajectory/steps")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let generator_metadata = trajectory
        .pointer("/trajectory/generatorMetadata")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let min_step = side_start.map_or(0, |start| {
        usize::try_from(start)
            .unwrap_or(usize::MAX)
            .min(steps.len())
    });

    let mut user_msg_count = 0u64;
    let mut agent_msg_count = 0u64;
    let mut tool_call_count = 0u64;
    let mut compaction_count = 0u64;
    let mut last_checkpoint: Option<(usize, &Value)> = None;
    let mut latest_checkpoint_any: Option<(usize, &Value)> = None;

    for (idx, step) in steps.iter().enumerate().skip(min_step) {
        let kind = step["type"].as_str().unwrap_or("");
        if kind == "CORTEX_STEP_TYPE_USER_INPUT" || step.get("userInput").is_some() {
            user_msg_count += 1;
        } else if kind == "CORTEX_STEP_TYPE_PLANNER_RESPONSE"
            || step.get("plannerResponse").is_some()
        {
            agent_msg_count += 1;
            if let Some(calls) = step
                .pointer("/plannerResponse/toolCalls")
                .and_then(Value::as_array)
            {
                tool_call_count += calls.len() as u64;
            }
        } else if kind == "CORTEX_STEP_TYPE_CHECKPOINT" || step.get("checkpoint").is_some() {
            latest_checkpoint_any = Some((idx, step));
            if step["status"].as_str() == Some("CORTEX_STEP_STATUS_DONE") {
                compaction_count += 1;
                last_checkpoint = Some((idx, step));
            }
        } else if !matches!(
            kind,
            "CORTEX_STEP_TYPE_SYSTEM_MESSAGE"
                | "CORTEX_STEP_TYPE_ERROR_MESSAGE"
                | "CORTEX_STEP_TYPE_EPHEMERAL_MESSAGE"
        ) {
            tool_call_count += 1;
        }
    }

    let mut last_chat_start: Option<&Value> = None;
    let mut last_gen_step_idx: Option<usize> = None;
    let mut last_usage: Option<ContextTokens> = None;
    let mut total_usage = ContextTokens::default();
    let mut any_usage = false;

    for meta in generator_metadata.iter().filter(|meta| {
        min_step == 0
            || meta
                .get("stepIndices")
                .and_then(Value::as_array)
                .is_some_and(|indices| {
                    indices
                        .iter()
                        .filter_map(as_u64)
                        .any(|idx| idx >= min_step as u64)
                })
    }) {
        if let Some(cs) = meta
            .pointer("/chatModel/chatStartMetadata")
            .filter(|v| v.is_object())
        {
            last_chat_start = Some(cs);
            last_gen_step_idx = meta
                .get("stepIndices")
                .and_then(Value::as_array)
                .and_then(|indices| indices.iter().filter_map(as_u64).max())
                .map(|n| n as usize);
        }
        if let Some(usage) = meta.pointer("/chatModel/usage").filter(|v| v.is_object()) {
            let ttft = meta
                .pointer("/chatModel/timeToFirstToken")
                .and_then(Value::as_str);
            let parsed = parse_usage_tokens(usage, ttft);
            accumulate_tokens(&mut total_usage, &parsed);
            any_usage = true;
            last_usage = Some(parsed);
        }
    }
    for step in &steps[min_step..] {
        let cp_usage = step
            .pointer("/checkpoint/modelUsage")
            .filter(|v| v.is_object())
            .or_else(|| {
                (step["type"].as_str() == Some("CORTEX_STEP_TYPE_CHECKPOINT")
                    || step.get("checkpoint").is_some())
                .then(|| step_retry_usage(step))
                .flatten()
            });
        if let Some(usage) = cp_usage {
            let parsed = parse_usage_tokens(usage, None);
            accumulate_tokens(&mut total_usage, &parsed);
            any_usage = true;
        }
    }

    let window_tokens = model_window_tokens(status, label).or_else(|| {
        last_chat_start
            .and_then(|cs| cs.pointer("/contextWindowMetadata/maxContextTokens"))
            .and_then(as_u64)
            .filter(|&n| n > 0)
    });

    let estimated_after_compaction =
        checkpoint_newer_than_generation(last_checkpoint, last_chat_start, last_gen_step_idx);

    let mut details = Vec::new();
    let mut categories = Vec::new();
    let mut notes = Vec::new();

    let used_tokens = if estimated_after_compaction {
        let (cp_idx, cp_step) =
            last_checkpoint.expect("checked by checkpoint_newer_than_generation");
        let cp_chat_start = cp_step
            .pointer("/checkpoint/modelInput/chatStartMetadata")
            .filter(|v| v.is_object());
        let sections_source = cp_chat_start
            .filter(|cs| has_native_sections(cs))
            .or_else(|| last_chat_start.filter(|cs| has_native_sections(cs)));

        let mut base = SectionBreakdown::default();
        if let Some(cs) = sections_source {
            base = parse_non_chat_sections(cs, &mut details);
        }

        let chat_map = last_chat_start
            .map(chat_history_item_map)
            .unwrap_or_default();

        let mut user_tokens = 0u64;
        let mut agent_tokens = checkpoint_summary_tokens(cp_step);
        let mut thinking_tokens = 0u64;
        let mut post_tool_def_tokens = 0u64;
        let mut tool_output_tokens = 0u64;

        for (idx, step) in steps.iter().enumerate().skip(cp_idx + 1) {
            let step_est = step_tokens(idx, step, &chat_map);
            user_tokens += step_est.user_messages;
            agent_tokens += step_est.agent_responses;
            thinking_tokens += step_est.thinking;
            post_tool_def_tokens += step_est.tool_definitions;
            tool_output_tokens += step_est.tool_outputs;
        }

        let tool_defs_total = base.tool_definitions + post_tool_def_tokens;
        let tool_defs_estimated = post_tool_def_tokens > 0;

        if sections_source.is_some() {
            push_category(
                &mut categories,
                "system_prompt",
                "System prompt",
                base.system_prompt,
                false,
            );
            push_category(
                &mut categories,
                "tool_definitions",
                "Tool definitions",
                tool_defs_total,
                tool_defs_estimated,
            );
            push_category(
                &mut categories,
                "mcp_tools",
                "MCP tools",
                base.mcp_tools,
                false,
            );
            push_category(
                &mut categories,
                "customizations",
                "Customizations",
                base.customizations,
                false,
            );
            push_category(
                &mut categories,
                "user_messages",
                "User messages",
                user_tokens,
                true,
            );
            push_category(
                &mut categories,
                "agent_responses",
                "Agent responses",
                agent_tokens,
                true,
            );
            push_category(
                &mut categories,
                "thinking",
                "Thinking",
                thinking_tokens,
                true,
            );
            push_category(
                &mut categories,
                "tool_outputs",
                "Tool outputs",
                tool_output_tokens,
                true,
            );
        }

        notes.push(ESTIMATED_AFTER_COMPACTION_NOTE.to_owned());
        Some(
            base.system_prompt
                + tool_defs_total
                + base.mcp_tools
                + base.customizations
                + user_tokens
                + agent_tokens
                + thinking_tokens
                + tool_output_tokens,
        )
    } else if let Some(cs) = last_chat_start {
        let has_sections = has_native_sections(cs);
        let base = parse_non_chat_sections(cs, &mut details);
        let chat = chat_tokens_by_category(cs, steps);
        let tool_defs_total = base.tool_definitions + chat.tool_definitions;

        if has_sections {
            push_category(
                &mut categories,
                "system_prompt",
                "System prompt",
                base.system_prompt,
                false,
            );
            push_category(
                &mut categories,
                "tool_definitions",
                "Tool definitions",
                tool_defs_total,
                false,
            );
            push_category(
                &mut categories,
                "mcp_tools",
                "MCP tools",
                base.mcp_tools,
                false,
            );
            push_category(
                &mut categories,
                "customizations",
                "Customizations",
                base.customizations,
                false,
            );
            push_category(
                &mut categories,
                "user_messages",
                "User messages",
                chat.user_messages,
                false,
            );
            push_category(
                &mut categories,
                "agent_responses",
                "Agent responses",
                chat.agent_responses,
                false,
            );
            push_category(
                &mut categories,
                "thinking",
                "Thinking",
                chat.thinking,
                false,
            );
            push_category(
                &mut categories,
                "tool_outputs",
                "Tool outputs",
                chat.tool_outputs,
                false,
            );
        }

        let sum = base.system_prompt
            + tool_defs_total
            + base.mcp_tools
            + base.customizations
            + chat.user_messages
            + chat.agent_responses
            + chat.thinking
            + chat.tool_outputs;
        cs.pointer("/contextWindowMetadata/estimatedTokensUsed")
            .and_then(as_u64)
            .filter(|n| *n > 0)
            .or_else(|| {
                last_usage
                    .as_ref()
                    .map(|u| u.input.unwrap_or(0) + u.output.unwrap_or(0))
                    .filter(|n| *n > 0)
            })
            .or_else(|| (sum > 0).then_some(sum))
    } else if let Some(tb) = token_base {
        let sys = tb.get("tokenBase").and_then(as_u64).unwrap_or(0);
        let cust = parse_token_base_customizations(tb, &mut details);
        if sys > 0 || cust > 0 {
            if sys > 0 {
                push_category(
                    &mut categories,
                    "system_prompt",
                    "System prompt",
                    sys,
                    false,
                );
            }
            if cust > 0 {
                push_category(
                    &mut categories,
                    "customizations",
                    "Customizations",
                    cust,
                    false,
                );
            }
            Some(sys + cust)
        } else {
            None
        }
    } else {
        None
    };

    let compaction = latest_checkpoint_any.map(|(cp_idx, cp_step)| {
        let status = cp_step["status"].as_str().unwrap_or("");
        let state = match status {
            "CORTEX_STEP_STATUS_DONE" => "completed",
            "CORTEX_STEP_STATUS_ERROR" | "CORTEX_STEP_STATUS_INVALID" => "failed",
            "CORTEX_STEP_STATUS_CANCELED"
            | "CORTEX_STEP_STATUS_INTERRUPTED"
            | "CORTEX_STEP_STATUS_CLEARED" => "cancelled",
            _ => "running",
        };
        let trigger = steps[min_step..cp_idx]
            .iter()
            .rev()
            .find(|s| {
                s["type"].as_str() == Some("CORTEX_STEP_TYPE_USER_INPUT")
                    || s.get("userInput").is_some()
            })
            .map(|s| {
                if is_compact_user_step(s) {
                    "manual".to_owned()
                } else {
                    "auto".to_owned()
                }
            });
        let before_tokens = cp_step
            .pointer("/checkpoint/modelInput/chatStartMetadata/contextWindowMetadata/estimatedTokensUsed")
            .and_then(as_u64)
            .filter(|n| *n > 0)
            .or_else(|| {
                let usage = cp_step
                    .pointer("/checkpoint/modelUsage")
                    .filter(|v| v.is_object())
                    .or_else(|| step_retry_usage(cp_step))?;
                let input = usage.get("inputTokens").and_then(as_u64).unwrap_or(0);
                let cache = usage.get("cacheReadTokens").and_then(as_u64).unwrap_or(0);
                let total = input.max(cache);
                (total > 0).then_some(total)
            })
            .or_else(|| {
                last_chat_start
                    .and_then(|cs| cs.pointer("/contextWindowMetadata/estimatedTokensUsed"))
                    .and_then(as_u64)
                    .filter(|n| *n > 0)
            });
        let after_tokens = if state == "completed" {
            if estimated_after_compaction {
                used_tokens
            } else {
                Some(checkpoint_summary_tokens(cp_step)).filter(|&n| n > 0)
            }
        } else {
            None
        };
        let id = cp_step
            .pointer("/checkpoint/checkpointIndex")
            .and_then(as_u64)
            .map(|n| n.to_string())
            .or_else(|| Some(format!("step-{cp_idx}")));
        ContextCompaction {
            id,
            state: state.to_owned(),
            trigger,
            before_tokens,
            after_tokens,
            reason: super::super::projection::step_error(cp_step).map(str::to_owned),
        }
    });

    let safety_checks = count_safety_checks(&steps[min_step..], children);
    if safety_checks > 0 {
        let plural = if safety_checks == 1 { "" } else { "s" };
        notes.push(format!(
            "Includes {safety_checks} Auto safety-model check{plural} (PolicyGuardian): Antigravity runs that command safety judge on the server outside recorded modelUsage and context window totals, so its calls and tokens are not reported or mixed into model or subagent counts."
        ));
    }

    let child_readings = child_usages(children);
    let compact_refusal = if side_start.is_some() {
        Some("Side conversations cannot be compacted.".into())
    } else if running {
        Some("Stop the running turn before compacting this conversation.".into())
    } else if user_msg_count == 0 {
        Some("Nothing to compact yet.".into())
    } else {
        None
    };
    let compact_supported = compact_refusal.is_none();

    ContextReading {
        used_tokens,
        window_tokens,
        estimated_after_compaction,
        categories,
        details,
        last_usage,
        total_usage: any_usage.then_some(total_usage),
        children: child_readings,
        message_count: Some(user_msg_count + agent_msg_count),
        tool_call_count: Some(tool_call_count),
        compaction_count: Some(compaction_count),
        compaction,
        last_checkpoint_index: last_checkpoint.map(|(idx, _)| idx),
        last_checkpoint_summary: last_checkpoint
            .and_then(|(_, step)| checkpoint_summary_text(step)),
        compact_supported,
        compact_refusal,
        notes,
    }
}

fn step_safety_checks(steps: &[Value]) -> usize {
    steps
        .iter()
        .filter_map(|step| {
            step.pointer("/metadata/preToolHookResults")
                .and_then(Value::as_array)
        })
        .map(Vec::len)
        .sum()
}

fn count_safety_checks(root_steps: &[Value], children: &[(String, Value)]) -> usize {
    let root = step_safety_checks(root_steps);
    let nested: usize = children
        .iter()
        .map(|(_, child)| {
            child
                .pointer("/trajectory/steps")
                .and_then(Value::as_array)
                .map_or(0, |steps| step_safety_checks(steps))
        })
        .sum();
    root + nested
}

fn note_auto_mode(reading: &mut ContextReading, mode: &str) {
    if mode == "auto"
        && !reading
            .notes
            .iter()
            .any(|note| note.contains("Auto safety-model"))
    {
        reading.notes.push(
            "Auto mode is active: if a command leaves the terminal sandbox, Antigravity runs an extra server-side safety-model check (PolicyGuardian) whose tokens are not reported in conversation modelUsage totals.".to_owned(),
        );
    }
}

fn is_compact_user_step(step: &Value) -> bool {
    if step
        .pointer("/userInput/userResponse")
        .and_then(Value::as_str)
        .is_some_and(|text| {
            let t = text.trim();
            t == "/compact" || t.starts_with("/compact ")
        })
    {
        return true;
    }
    step.pointer("/userInput/items")
        .and_then(Value::as_array)
        .is_some_and(|items| {
            items.iter().any(|item| {
                item.pointer("/item/slashCommand/info/name")
                    .and_then(Value::as_str)
                    == Some("compact")
                    || item.get("text").and_then(Value::as_str).is_some_and(|t| {
                        let t = t.trim();
                        t == "/compact" || t.starts_with("/compact ")
                    })
            })
        })
}

fn parse_token_base_customizations(tb: &Value, details: &mut Vec<ContextDetail>) -> u64 {
    let Some(cust) = tb.get("customizationTokenBase") else {
        return 0;
    };
    if let Some(n) = as_u64(cust) {
        return n;
    }
    let Some(map) = cust.as_object() else {
        return 0;
    };
    let mut sum = 0u64;
    for (name, val) in map.iter().take(512) {
        if let Some(tokens) = as_u64(val).filter(|&n| n > 0) {
            sum = sum.saturating_add(tokens);
            details.push(ContextDetail {
                kind: "customization".into(),
                name: name.clone(),
                tokens: Some(tokens),
                detail: None,
            });
        }
    }
    sum
}

fn push_category(
    categories: &mut Vec<ContextCategory>,
    id: &str,
    label: &str,
    tokens: u64,
    estimated: bool,
) {
    if tokens > 0 || id == "system_prompt" {
        categories.push(ContextCategory {
            id: id.to_owned(),
            label: label.to_owned(),
            tokens: Some(tokens),
            kind: "used".to_owned(),
            estimated,
            detail: None,
        });
    }
}

fn model_window_tokens(status: &Value, label: &str) -> Option<u64> {
    account::configs(status)
        .find(|row| row["label"].as_str() == Some(label) || row["modelId"].as_str() == Some(label))
        .and_then(|row| row.get("maxTokens"))
        .and_then(as_u64)
        .filter(|n| *n > 0)
}

fn has_native_sections(chat_start: &Value) -> bool {
    chat_start
        .get("sectionTokenCounts")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty())
        || chat_start
            .pointer("/contextWindowMetadata/tokenBreakdown/groups")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty())
}

#[derive(Default)]
struct SectionBreakdown {
    system_prompt: u64,
    tool_definitions: u64,
    mcp_tools: u64,
    customizations: u64,
}

fn parse_non_chat_sections(
    chat_start: &Value,
    details: &mut Vec<ContextDetail>,
) -> SectionBreakdown {
    let mut out = SectionBreakdown::default();
    if let Some(sections) = chat_start
        .get("sectionTokenCounts")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
    {
        for sec in sections {
            let total = sec.get("totalTokens").and_then(as_u64).unwrap_or(0);
            match sec.get("section").and_then(Value::as_str).unwrap_or("") {
                "SECTION_TYPE_SYSTEM_PROMPT" => out.system_prompt += total,
                "SECTION_TYPE_SYSTEM_TOOLS" => out.tool_definitions += total,
                "SECTION_TYPE_MCP_TOOLS" => {
                    out.mcp_tools += total;
                    push_section_items(sec, "mcp_tool", details);
                }
                "SECTION_TYPE_SUBAGENTS"
                | "SECTION_TYPE_RULES"
                | "SECTION_TYPE_WORKFLOWS"
                | "SECTION_TYPE_LEGACY_WORKFLOWS"
                | "SECTION_TYPE_SKILLS"
                | "SECTION_TYPE_PLUGINS" => {
                    out.customizations += total;
                    push_section_items(sec, "customization", details);
                }
                _ => {}
            }
        }
        return out;
    }

    let Some(groups) = chat_start
        .pointer("/contextWindowMetadata/tokenBreakdown/groups")
        .and_then(Value::as_array)
    else {
        return out;
    };
    for group in groups {
        let total = group
            .get("numTokens")
            .or_else(|| group.get("totalTokens"))
            .and_then(as_u64)
            .unwrap_or(0);
        match group.get("type").and_then(Value::as_str).unwrap_or("") {
            "TOKEN_TYPE_SYSTEM_PROMPT" => {
                // Matches `agy` `collectStats` (`0x904a8a2..0x904a9cf`): children
                // named `skills`, `subagents`, or `flows` are carved out of the
                // system prompt into customizations.
                let mut carved = 0u64;
                for child in group
                    .get("children")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let name = child.get("name").and_then(Value::as_str).unwrap_or("");
                    let count = child
                        .get("numTokens")
                        .or_else(|| child.get("count"))
                        .and_then(as_u64)
                        .unwrap_or(0);
                    if matches!(name, "skills" | "subagents" | "flows") && count > 0 {
                        carved = carved.saturating_add(count);
                        details.push(ContextDetail {
                            kind: "customization".into(),
                            name: name.to_owned(),
                            tokens: Some(count),
                            detail: None,
                        });
                    }
                }
                let carved = carved.min(total);
                out.customizations += carved;
                out.system_prompt += total - carved;
            }
            "TOKEN_TYPE_TOOLS" | "TOKEN_TYPE_SYSTEM_TOOLS" => {
                let mut mcp = 0u64;
                for child in group
                    .get("children")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .take(512)
                {
                    if child.get("source").and_then(Value::as_str) == Some("TOKEN_SOURCE_MCP") {
                        let count = child
                            .get("numTokens")
                            .or_else(|| child.get("count"))
                            .and_then(as_u64)
                            .unwrap_or(0);
                        mcp = mcp.saturating_add(count);
                        if let Some(name) = child
                            .get("name")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                        {
                            details.push(ContextDetail {
                                kind: "mcp_tool".into(),
                                name: name.to_owned(),
                                tokens: (count > 0).then_some(count),
                                detail: None,
                            });
                        }
                    }
                }
                let mcp = mcp.min(total);
                out.mcp_tools += mcp;
                out.tool_definitions += total - mcp;
            }
            "TOKEN_TYPE_MCP_TOOLS" => {
                out.mcp_tools += total;
                push_group_children(group, "mcp_tool", details);
            }
            "TOKEN_TYPE_CUSTOMIZATIONS"
            | "TOKEN_TYPE_RULES"
            | "TOKEN_TYPE_SKILLS"
            | "TOKEN_TYPE_SUBAGENTS"
            | "TOKEN_TYPE_WORKFLOWS"
            | "TOKEN_TYPE_PLUGINS" => {
                out.customizations += total;
                push_group_children(group, "customization", details);
            }
            _ => {}
        }
    }
    out
}

fn push_section_items(sec: &Value, kind: &str, details: &mut Vec<ContextDetail>) {
    for item in sec
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(512)
    {
        let Some(name) = item
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let tokens = item.get("count").and_then(as_u64);
        let detail = item
            .get("description")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        details.push(ContextDetail {
            kind: kind.to_owned(),
            name: name.to_owned(),
            tokens,
            detail,
        });
    }
}

fn push_group_children(group: &Value, kind: &str, details: &mut Vec<ContextDetail>) {
    for item in group
        .get("children")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(512)
    {
        let Some(name) = item
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let tokens = item
            .get("numTokens")
            .or_else(|| item.get("count"))
            .and_then(as_u64);
        let detail = item
            .get("description")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        details.push(ContextDetail {
            kind: kind.to_owned(),
            name: name.to_owned(),
            tokens,
            detail,
        });
    }
}

#[derive(Default)]
struct ChatCategoryTokens {
    user_messages: u64,
    agent_responses: u64,
    thinking: u64,
    tool_definitions: u64,
    tool_outputs: u64,
}

/// Matches `agy`'s `chatTokensByCategory` (`0x904ab40`), supporting both
/// `sectionTokenCounts` and 2.22.0 `contextWindowMetadata.tokenBreakdown.groups`.
fn chat_tokens_by_category(chat_start: &Value, steps: &[Value]) -> ChatCategoryTokens {
    let mut out = ChatCategoryTokens::default();
    if let Some(sections) = chat_start
        .get("sectionTokenCounts")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
    {
        for sec in sections {
            if sec.get("section").and_then(Value::as_str) != Some("SECTION_TYPE_CHAT_HISTORY") {
                continue;
            }
            let section_total = sec.get("totalTokens").and_then(as_u64).unwrap_or(0);
            let items = sec.get("items").and_then(Value::as_array);
            attribute_chat_items(
                &mut out,
                section_total,
                items.map(Vec::as_slice).unwrap_or(&[]),
                steps,
            );
        }
        return out;
    }

    let Some(groups) = chat_start
        .pointer("/contextWindowMetadata/tokenBreakdown/groups")
        .and_then(Value::as_array)
    else {
        return out;
    };
    for group in groups {
        if group.get("type").and_then(Value::as_str) != Some("TOKEN_TYPE_CHAT_MESSAGES") {
            continue;
        }
        let section_total = group
            .get("numTokens")
            .or_else(|| group.get("totalTokens"))
            .and_then(as_u64)
            .unwrap_or(0);
        let children = group.get("children").and_then(Value::as_array);
        attribute_chat_items(
            &mut out,
            section_total,
            children.map(Vec::as_slice).unwrap_or(&[]),
            steps,
        );
    }
    out
}

fn attribute_chat_items(
    out: &mut ChatCategoryTokens,
    section_total: u64,
    items: &[Value],
    steps: &[Value],
) {
    let mut attributed = 0u64;
    for item in items {
        let count = item
            .get("count")
            .or_else(|| item.get("numTokens"))
            .and_then(as_u64)
            .unwrap_or(0);
        if count == 0 {
            continue;
        }
        let Some(step_idx) = item
            .get("identifier")
            .or_else(|| item.get("name"))
            .and_then(Value::as_str)
            .and_then(parse_step_identifier)
            .filter(|&idx| idx < steps.len())
        else {
            continue;
        };
        attributed += count;
        let step = &steps[step_idx];
        let kind = step["type"].as_str().unwrap_or("");
        if kind == "CORTEX_STEP_TYPE_USER_INPUT" || step.get("userInput").is_some() {
            out.user_messages += count;
        } else if kind == "CORTEX_STEP_TYPE_PLANNER_RESPONSE"
            || step.get("plannerResponse").is_some()
        {
            let (resp, think, tools) = split_planner_response_tokens(step, count);
            out.agent_responses += resp;
            out.thinking += think;
            out.tool_definitions += tools;
        } else {
            out.tool_outputs += count;
        }
    }
    if section_total > attributed {
        out.agent_responses += section_total - attributed;
    }
}

fn chat_history_item_map(chat_start: &Value) -> std::collections::BTreeMap<usize, u64> {
    let mut map = std::collections::BTreeMap::new();
    if let Some(sections) = chat_start
        .get("sectionTokenCounts")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
    {
        for sec in sections {
            if sec.get("section").and_then(Value::as_str) != Some("SECTION_TYPE_CHAT_HISTORY") {
                continue;
            }
            for item in sec
                .get("items")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let (Some(idx), Some(count)) = (
                    item.get("identifier")
                        .and_then(Value::as_str)
                        .and_then(parse_step_identifier),
                    item.get("count").and_then(as_u64).filter(|&n| n > 0),
                ) {
                    map.insert(idx, count);
                }
            }
        }
        return map;
    }

    let Some(groups) = chat_start
        .pointer("/contextWindowMetadata/tokenBreakdown/groups")
        .and_then(Value::as_array)
    else {
        return map;
    };
    for group in groups {
        if group.get("type").and_then(Value::as_str) != Some("TOKEN_TYPE_CHAT_MESSAGES") {
            continue;
        }
        for item in group
            .get("children")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let (Some(idx), Some(count)) = (
                item.get("identifier")
                    .or_else(|| item.get("name"))
                    .and_then(Value::as_str)
                    .and_then(parse_step_identifier),
                item.get("numTokens")
                    .or_else(|| item.get("count"))
                    .and_then(as_u64)
                    .filter(|&n| n > 0),
            ) {
                map.insert(idx, count);
            }
        }
    }
    map
}

fn parse_step_identifier(identifier: &str) -> Option<usize> {
    let (prefix, _) = identifier.split_once(':')?;
    prefix.trim().parse::<usize>().ok()
}

fn split_planner_response_tokens(step: &Value, count: u64) -> (u64, u64, u64) {
    let Some(pr) = step.get("plannerResponse") else {
        return (count, 0, 0);
    };
    let tool_chars = pr
        .get("toolCalls")
        .and_then(Value::as_array)
        .filter(|calls| !calls.is_empty())
        .and_then(|calls| serde_json::to_string(calls).ok())
        .map_or(0, |s| s.len() as u64);
    let tool_tokens = (tool_chars / 4).min(count);
    let msg_tokens = count - tool_tokens;
    let resp_len = pr
        .get("modifiedResponse")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| pr.get("response").and_then(Value::as_str))
        .map_or(0, |s| s.len() as u64);
    let think_len = pr
        .get("thinking")
        .and_then(Value::as_str)
        .map_or(0, |s| s.len() as u64);
    let total_len = resp_len + think_len;
    if total_len > 0 && think_len > 0 {
        let think_tokens = (msg_tokens * think_len) / total_len;
        (msg_tokens - think_tokens, think_tokens, tool_tokens)
    } else {
        (msg_tokens, 0, tool_tokens)
    }
}

/// Matches `agy`'s `checkpointNewerThanGeneration` (`0x904cb00`).
fn checkpoint_newer_than_generation(
    last_checkpoint: Option<(usize, &Value)>,
    last_chat_start: Option<&Value>,
    last_gen_step_idx: Option<usize>,
) -> bool {
    let Some((cp_idx, cp_step)) = last_checkpoint else {
        return false;
    };
    let Some(cs) = last_chat_start else {
        return true;
    };
    let cp_ts = cp_step
        .pointer("/metadata/completedAt")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            cp_step
                .pointer("/metadata/createdAt")
                .and_then(Value::as_str)
        });
    let cs_ts = cs.get("createdAt").and_then(Value::as_str);
    if let (Some(cp_str), Some(cs_str)) = (cp_ts, cs_ts)
        && let (Ok(cp_time), Ok(cs_time)) = (
            chrono::DateTime::parse_from_rfc3339(cp_str),
            chrono::DateTime::parse_from_rfc3339(cs_str),
        )
    {
        return cp_time >= cs_time;
    }
    let cs_step = cs
        .get("latestStableMessageIndex")
        .or_else(|| cs.get("startStepIndex"))
        .and_then(as_u64)
        .map(|n| n as usize)
        .or(last_gen_step_idx)
        .unwrap_or(0);
    cp_idx >= cs_step
}

fn checkpoint_summary_text(step: &Value) -> Option<String> {
    let cp = step.get("checkpoint")?;
    let intent = cp
        .get("userIntent")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let summary = cp
        .get("sessionSummary")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match (intent, summary) {
        (Some(i), Some(s)) => Some(format!("{i}\n{s}")),
        (Some(i), None) => Some(i.to_owned()),
        (None, Some(s)) => Some(s.to_owned()),
        (None, None) => None,
    }
}

fn step_retry_usage(step: &Value) -> Option<&Value> {
    step.pointer("/metadata/retryInfos")
        .and_then(Value::as_array)
        .and_then(|infos| infos.last())
        .and_then(|info| info.get("usage"))
        .filter(|v| v.is_object())
}

/// Matches `agy`'s `checkpointSummaryTokens` (`0x904ccc0`) and
/// `render.CompactionTokens` (`0x8e32ce0`).
pub(crate) fn checkpoint_summary_tokens(step: &Value) -> u64 {
    if let Some(cp) = step.get("checkpoint") {
        let intent_len = cp
            .get("userIntent")
            .and_then(Value::as_str)
            .map_or(0, |s| s.len() as u64);
        let summary_len = cp
            .get("sessionSummary")
            .and_then(Value::as_str)
            .map_or(0, |s| s.len() as u64);
        let snapshots = cp
            .get("codeSnapshots")
            .and_then(Value::as_array)
            .map_or(0, |a| a.len() as u64);
        let tokens = (intent_len + summary_len) / 4 + snapshots * 500;
        if tokens > 0 {
            return tokens;
        }
    }
    if let Some(usage) = step
        .pointer("/checkpoint/modelUsage")
        .filter(|v| v.is_object())
        .or_else(|| step_retry_usage(step))
        && let Some(out) = usage
            .get("responseOutputTokens")
            .or_else(|| usage.get("outputTokens"))
            .and_then(as_u64)
            .filter(|&n| n > 0)
    {
        return out;
    }
    u64::from(step.get("checkpoint").is_some())
}

/// Matches `agy`'s `stepTokens` (`0x904cd80`) and `estimateStepTokens` (`0x904cde0`).
fn step_tokens(
    idx: usize,
    step: &Value,
    chat_map: &std::collections::BTreeMap<usize, u64>,
) -> ChatCategoryTokens {
    let mut out = ChatCategoryTokens::default();
    let kind = step["type"].as_str().unwrap_or("");
    if let Some(&count) = chat_map.get(&idx) {
        match kind {
            "CORTEX_STEP_TYPE_USER_INPUT" => out.user_messages = count,
            "CORTEX_STEP_TYPE_PLANNER_RESPONSE" => {
                let (resp, think, tools) = split_planner_response_tokens(step, count);
                out.agent_responses = resp;
                out.thinking = think;
                out.tool_definitions = tools;
            }
            _ => out.tool_outputs = count,
        }
        return out;
    }
    match kind {
        "CORTEX_STEP_TYPE_USER_INPUT" => {
            let len = step
                .pointer("/userInput/userResponse")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(|s| s.len() as u64)
                .or_else(|| {
                    step.get("userInput")
                        .and_then(|u| serde_json::to_string(u).ok())
                        .map(|s| s.len() as u64)
                })
                .unwrap_or(0);
            out.user_messages = len / 4;
        }
        "CORTEX_STEP_TYPE_PLANNER_RESPONSE" => {
            if let Some(pr) = step.get("plannerResponse") {
                let resp_len = pr
                    .get("modifiedResponse")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .or_else(|| pr.get("response").and_then(Value::as_str))
                    .map_or(0, |s| s.len() as u64);
                let think_len = pr
                    .get("thinking")
                    .and_then(Value::as_str)
                    .map_or(0, |s| s.len() as u64);
                let tool_len = pr
                    .get("toolCalls")
                    .and_then(Value::as_array)
                    .filter(|calls| !calls.is_empty())
                    .and_then(|calls| serde_json::to_string(calls).ok())
                    .map_or(0, |s| s.len() as u64);
                out.agent_responses = resp_len / 4;
                out.thinking = think_len / 4;
                out.tool_definitions = tool_len / 4;
            }
        }
        _ => {
            let mut copy = step.clone();
            if let Some(obj) = copy.as_object_mut() {
                obj.remove("metadata");
                obj.remove("type");
                obj.remove("status");
            }
            let len = serde_json::to_string(&copy).map_or(0, |s| s.len() as u64);
            out.tool_outputs = len / 4;
        }
    }
    out
}

pub(crate) fn parse_usage_tokens(usage: &Value, ttft: Option<&str>) -> ContextTokens {
    let input = usage.get("inputTokens").and_then(as_u64);
    let output = usage.get("outputTokens").and_then(as_u64);
    let cache_read = usage.get("cacheReadTokens").and_then(as_u64);
    let cache_write = usage.get("cacheCreationTokens").and_then(as_u64);
    let reasoning = usage.get("thinkingOutputTokens").and_then(as_u64);
    let total = match (input, output) {
        (Some(i), Some(o)) => Some(i.saturating_add(o)),
        (Some(i), None) => Some(i),
        (None, Some(o)) => Some(o),
        (None, None) => None,
    };
    ContextTokens {
        input,
        cached_input: cache_read,
        cache_read,
        cache_write,
        output,
        reasoning,
        prompt: input,
        total,
        duration_ms: ttft.and_then(parse_duration_ms),
    }
}

fn accumulate_tokens(total: &mut ContextTokens, next: &ContextTokens) {
    fn add(a: &mut Option<u64>, b: Option<u64>) {
        if let Some(v) = b {
            *a = Some(a.unwrap_or(0).saturating_add(v));
        }
    }
    add(&mut total.input, next.input);
    add(&mut total.cached_input, next.cached_input);
    add(&mut total.cache_read, next.cache_read);
    add(&mut total.cache_write, next.cache_write);
    add(&mut total.output, next.output);
    add(&mut total.reasoning, next.reasoning);
    add(&mut total.prompt, next.prompt);
    add(&mut total.total, next.total);
    add(&mut total.duration_ms, next.duration_ms);
}

fn child_usages(children: &[(String, Value)]) -> Vec<ContextChildUsage> {
    let mut out = Vec::new();
    for (id, traj) in children.iter().take(512) {
        let Some(metas) = traj
            .pointer("/trajectory/generatorMetadata")
            .and_then(Value::as_array)
        else {
            continue;
        };
        let mut total = ContextTokens::default();
        let mut any = false;
        for meta in metas {
            if let Some(usage) = meta.pointer("/chatModel/usage").filter(|v| v.is_object()) {
                let ttft = meta
                    .pointer("/chatModel/timeToFirstToken")
                    .and_then(Value::as_str);
                accumulate_tokens(&mut total, &parse_usage_tokens(usage, ttft));
                any = true;
            }
        }
        if any {
            out.push(ContextChildUsage {
                id: id.clone(),
                tokens: total,
            });
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

fn parse_duration_ms(raw: &str) -> Option<u64> {
    let seconds = raw.trim().strip_suffix('s')?.parse::<f64>().ok()?;
    if !seconds.is_finite() || seconds < 0.0 {
        return None;
    }
    Some((seconds * 1000.0).round() as u64)
}

fn as_u64(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_status() -> Value {
        json!({
            "userStatus": {
                "cascadeModelConfigData": {
                    "clientModelConfigs": [
                        {
                            "label": "Gemini 3.6 Flash (Low)",
                            "modelId": "gemini-3.6-flash-low",
                            "modelOrAlias": { "model": "MODEL_PLACEHOLDER_M73" },
                            "maxTokens": 1_000_000
                        }
                    ]
                }
            }
        })
    }

    #[test]
    fn baseline_reading_before_generation_uses_get_token_base() {
        let status = fixture_status();
        let token_base = json!({
            "tokenBase": 12217,
            "maxTokenBase": 30000,
            "customizationTokenBase": 333,
            "customizationBudget": 10000,
            "remainingBudget": 9667,
            "rulesBudget": 5000,
            "remainingRulesBudget": 4667
        });
        let traj = json!({
            "trajectory": {
                "cascadeId": "00000000-0000-0000-0000-000000000001",
                "trajectoryId": "traj-1"
            },
            "status": "CASCADE_RUN_STATUS_IDLE"
        });
        let reading = collect_context_stats(
            &status,
            "Gemini 3.6 Flash (Low)",
            Some(&token_base),
            &traj,
            &[],
            false,
        );
        assert_eq!(reading.window_tokens, Some(1_000_000));
        assert_eq!(reading.used_tokens, Some(12217 + 333));
        assert!(!reading.estimated_after_compaction);
        assert_eq!(reading.message_count, Some(0));
        assert_eq!(reading.compaction_count, Some(0));
        assert!(!reading.compact_supported);
        assert_eq!(
            reading.compact_refusal.as_deref(),
            Some("Nothing to compact yet.")
        );
        assert_eq!(
            reading
                .categories
                .iter()
                .map(|c| (c.id.as_str(), c.tokens, c.estimated))
                .collect::<Vec<_>>(),
            vec![
                ("system_prompt", Some(12217), false),
                ("customizations", Some(333), false),
            ]
        );
    }

    #[test]
    fn post_generation_reading_splits_sections_and_chat_history_and_tracks_post_compaction_estimate()
     {
        let status = fixture_status();
        let mut traj = json!({
            "trajectory": {
                "cascadeId": "00000000-0000-0000-0000-000000000001",
                "trajectoryId": "traj-1",
                "steps": [
                    {
                        "type": "CORTEX_STEP_TYPE_USER_INPUT",
                        "status": "CORTEX_STEP_STATUS_DONE",
                        "userInput": { "userResponse": "Reply with PONG only." }
                    },
                    {
                        "type": "CORTEX_STEP_TYPE_PLANNER_RESPONSE",
                        "status": "CORTEX_STEP_STATUS_DONE",
                        "plannerResponse": {
                            "response": "PONG",
                            "thinking": "Thinking briefly about PONG."
                        }
                    }
                ],
                "generatorMetadata": [
                    {
                        "stepIndices": [1],
                        "chatModel": {
                            "model": "MODEL_PLACEHOLDER_M73",
                            "timeToFirstToken": "1.201658272s",
                            "usage": {
                                "model": "MODEL_GOOGLE_GEMINI_2_5_FLASH",
                                "inputTokens": "14767",
                                "outputTokens": "51",
                                "responseOutputTokens": "5",
                                "thinkingOutputTokens": "46",
                                "cacheReadTokens": "12668"
                            },
                            "chatStartMetadata": {
                                "createdAt": "2026-10-17T07:03:03.903771705Z",
                                "latestStableMessageIndex": 1,
                                "startStepIndex": 0,
                                "contextWindowMetadata": {
                                    "estimatedTokensUsed": 14767
                                },
                                "sectionTokenCounts": [
                                    { "section": "SECTION_TYPE_SYSTEM_PROMPT", "totalTokens": 10045 },
                                    { "section": "SECTION_TYPE_SYSTEM_TOOLS", "totalTokens": 3180 },
                                    {
                                        "section": "SECTION_TYPE_MCP_TOOLS",
                                        "totalTokens": 120,
                                        "items": [
                                            { "name": "probe_echo", "description": "Echo tool", "count": 120 }
                                        ]
                                    },
                                    {
                                        "section": "SECTION_TYPE_RULES",
                                        "totalTokens": 1358,
                                        "items": [
                                            { "name": "/workspace/AGENTS.md", "description": "AGENTS", "count": 1358 }
                                        ]
                                    },
                                    {
                                        "section": "SECTION_TYPE_CHAT_HISTORY",
                                        "totalTokens": 184,
                                        "items": [
                                            {
                                                "name": "chat_message",
                                                "description": "userInput",
                                                "identifier": "0: CORTEX_STEP_TYPE_USER_INPUT",
                                                "count": 124
                                            },
                                            {
                                                "name": "chat_message",
                                                "description": "plannerResponse",
                                                "identifier": "1: CORTEX_STEP_TYPE_PLANNER_RESPONSE",
                                                "count": 60
                                            }
                                        ]
                                    }
                                ]
                            }
                        }
                    }
                ]
            },
            "status": "CASCADE_RUN_STATUS_IDLE"
        });

        let reading =
            collect_context_stats(&status, "Gemini 3.6 Flash (Low)", None, &traj, &[], false);
        assert_eq!(reading.used_tokens, Some(14767));
        assert!(!reading.estimated_after_compaction);
        assert!(reading.notes.is_empty());
        assert!(reading.compact_supported);
        assert_eq!(reading.compact_refusal, None);
        assert_eq!(
            reading.last_usage.as_ref().and_then(|u| u.input),
            Some(14767)
        );
        assert_eq!(reading.last_usage.as_ref().and_then(|u| u.output), Some(51));
        assert_eq!(
            reading.last_usage.as_ref().and_then(|u| u.reasoning),
            Some(46)
        );
        assert_eq!(
            reading.last_usage.as_ref().and_then(|u| u.cache_read),
            Some(12668)
        );
        assert_eq!(
            reading.last_usage.as_ref().and_then(|u| u.duration_ms),
            Some(1202)
        );
        assert_eq!(reading.details.len(), 2);

        // Now append a manual `/compact` user step and a completed `CORTEX_STEP_TYPE_CHECKPOINT` step
        // newer than `lastChatStart.createdAt`, matching live 2.22.0 `/compact`.
        let steps = traj
            .pointer_mut("/trajectory/steps")
            .unwrap()
            .as_array_mut()
            .unwrap();
        steps.push(json!({
            "type": "CORTEX_STEP_TYPE_USER_INPUT",
            "status": "CORTEX_STEP_STATUS_DONE",
            "userInput": { "userResponse": "/compact" }
        }));
        let intent = "The user wanted a single-word PONG response.";
        let summary = "Replied with PONG as requested.";
        steps.push(json!({
            "type": "CORTEX_STEP_TYPE_CHECKPOINT",
            "status": "CORTEX_STEP_STATUS_DONE",
            "metadata": {
                "createdAt": "2026-10-17T07:03:06.178223039Z",
                "completedAt": "2026-10-17T07:03:09.754175722Z"
            },
            "checkpoint": {
                "checkpointIndex": 0,
                "includedStepIndexEnd": 2,
                "userIntent": intent,
                "sessionSummary": summary,
                "modelInput": {
                    "chatStartMetadata": {
                        "createdAt": "2026-10-17T07:03:06.178652267Z",
                        "contextWindowMetadata": {
                            "estimatedTokensUsed": 14650
                        },
                        "sectionTokenCounts": [
                            { "section": "SECTION_TYPE_SYSTEM_PROMPT", "totalTokens": 10045 },
                            { "section": "SECTION_TYPE_SYSTEM_TOOLS", "totalTokens": 3180 },
                            { "section": "SECTION_TYPE_RULES", "totalTokens": 1358 }
                        ]
                    }
                },
                "modelUsage": {
                    "model": "MODEL_GOOGLE_GEMINI_2_5_FLASH",
                    "inputTokens": "14650",
                    "outputTokens": "263",
                    "thinkingOutputTokens": "188",
                    "cacheReadTokens": "12553"
                }
            }
        }));

        let post_compact =
            collect_context_stats(&status, "Gemini 3.6 Flash (Low)", None, &traj, &[], false);
        assert!(post_compact.estimated_after_compaction);
        assert_eq!(
            post_compact.notes,
            vec![ESTIMATED_AFTER_COMPACTION_NOTE.to_owned()]
        );
        let expected_summary_tokens = ((intent.len() + summary.len()) as u64 / 4).max(1);
        let expected_used = 10045 + 3180 + 1358 + expected_summary_tokens;
        assert_eq!(post_compact.used_tokens, Some(expected_used));
        assert_eq!(post_compact.compaction_count, Some(1));
        let comp = post_compact.compaction.as_ref().unwrap();
        assert_eq!(comp.state, "completed");
        assert_eq!(comp.trigger.as_deref(), Some("manual"));
        assert_eq!(comp.before_tokens, Some(14650));
        assert_eq!(comp.after_tokens, Some(expected_used));
        assert!(
            post_compact
                .categories
                .iter()
                .any(|c| c.id == "system_prompt" && !c.estimated)
        );
        assert!(
            post_compact
                .categories
                .iter()
                .any(|c| c.id == "agent_responses"
                    && c.estimated
                    && c.tokens == Some(expected_summary_tokens))
        );
    }

    #[test]
    fn prod_ui_token_breakdown_groups_and_slash_compact_checkpoint_retry_usage() {
        let status = json!({
            "userStatus": {
                "cascadeModelConfigData": {
                    "clientModelConfigs": [
                        {
                            "label": "Gemini 3.8 Flash (Low)",
                            "modelOrAlias": { "model": "MODEL_PLACEHOLDER_M320" }
                        }
                    ]
                }
            }
        });
        let mut traj = json!({
            "trajectory": {
                "cascadeId": "3991e780-1111-2222-3333-444444444444",
                "trajectoryId": "traj-2220",
                "steps": [
                    {
                        "type": "CORTEX_STEP_TYPE_USER_INPUT",
                        "status": "CORTEX_STEP_STATUS_DONE",
                        "userInput": {
                            "items": [{"text": "Reply with the single word OK."}],
                            "userResponse": "Reply with the single word OK."
                        }
                    },
                    {
                        "type": "CORTEX_STEP_TYPE_PLANNER_RESPONSE",
                        "status": "CORTEX_STEP_STATUS_DONE",
                        "plannerResponse": { "response": "OK" }
                    }
                ],
                "generatorMetadata": [
                    {
                        "stepIndices": [1],
                        "chatModel": {
                            "model": "MODEL_PLACEHOLDER_M320",
                            "timeToFirstToken": "2.570322405s",
                            "usage": {
                                "model": "MODEL_PLACEHOLDER_M320",
                                "inputTokens": "14144",
                                "outputTokens": "1",
                                "responseOutputTokens": "1"
                            },
                            "chatStartMetadata": {
                                "checkpointIndex": -1,
                                "contextWindowMetadata": {
                                    "maxContextTokens": 256000,
                                    "estimatedTokensUsed": 20254,
                                    "tokenBreakdown": {
                                        "totalTokens": 20254,
                                        "groups": [
                                            {
                                                "name": "System Prompt",
                                                "type": "TOKEN_TYPE_SYSTEM_PROMPT",
                                                "numTokens": 7013,
                                                "children": [
                                                    {"name": "identity", "numTokens": 4692},
                                                    {"name": "skills", "numTokens": 1668},
                                                    {"name": "subagents", "numTokens": 653}
                                                ]
                                            },
                                            {
                                                "name": "Tools",
                                                "type": "TOKEN_TYPE_TOOLS",
                                                "numTokens": 13086
                                            },
                                            {
                                                "name": "Chat Messages",
                                                "type": "TOKEN_TYPE_CHAT_MESSAGES",
                                                "numTokens": 155,
                                                "children": [
                                                    {"name": "0: USER_INPUT", "numTokens": 155}
                                                ]
                                            }
                                        ]
                                    }
                                }
                            }
                        }
                    }
                ]
            },
            "status": "CASCADE_RUN_STATUS_IDLE"
        });

        let r1 = collect_context_stats(&status, "Gemini 3.8 Flash (Low)", None, &traj, &[], false);
        assert_eq!(r1.window_tokens, Some(256_000));
        assert_eq!(r1.used_tokens, Some(20_254));
        assert_eq!(
            r1.categories
                .iter()
                .map(|c| (c.id.as_str(), c.tokens, c.estimated))
                .collect::<Vec<_>>(),
            vec![
                ("system_prompt", Some(4692), false),
                ("tool_definitions", Some(13086), false),
                ("customizations", Some(2321), false),
                ("user_messages", Some(155), false),
            ]
        );

        let steps = traj
            .pointer_mut("/trajectory/steps")
            .unwrap()
            .as_array_mut()
            .unwrap();
        steps.push(json!({
            "type": "CORTEX_STEP_TYPE_USER_INPUT",
            "status": "CORTEX_STEP_STATUS_DONE",
            "userInput": {
                "items": [{
                    "item": {
                        "slashCommand": {
                            "info": { "name": "compact", "type": "SLASH_COMMAND_TYPE_SYSTEM" },
                            "argumentValues": {}
                        }
                    }
                }]
            }
        }));
        steps.push(json!({
            "type": "CORTEX_STEP_TYPE_CHECKPOINT",
            "status": "CORTEX_STEP_STATUS_DONE",
            "metadata": {
                "createdAt": "2026-10-17T15:18:43.180027337Z",
                "completedAt": "2026-10-17T15:18:47.093334413Z",
                "retryInfos": [{
                    "usage": {
                        "inputTokens": "14721",
                        "outputTokens": "203",
                        "responseOutputTokens": "203"
                    }
                }]
            },
            "checkpoint": { "userIntent": "", "sessionSummary": "" }
        }));

        let r2 = collect_context_stats(&status, "Gemini 3.8 Flash (Low)", None, &traj, &[], false);
        assert!(r2.estimated_after_compaction);
        assert_eq!(r2.compaction_count, Some(1));
        assert_eq!(r2.used_tokens, Some(4692 + 13086 + 2321 + 203));
        let comp = r2.compaction.as_ref().unwrap();
        assert_eq!(comp.state, "completed");
        assert_eq!(comp.trigger.as_deref(), Some("manual"));
        assert_eq!(comp.before_tokens, Some(14721));
        assert_eq!(comp.after_tokens, Some(4692 + 13086 + 2321 + 203));
        assert_eq!(
            r2.total_usage.as_ref().and_then(|u| u.input),
            Some(14144 + 14721)
        );
        assert_eq!(
            r2.total_usage.as_ref().and_then(|u| u.output),
            Some(1 + 203)
        );
    }

    #[test]
    fn auto_safety_checks_are_noted_without_mixing_into_model_tokens() {
        let status = fixture_status();
        let traj = json!({
            "trajectory": {
                "cascadeId": "00000000-0000-0000-0000-000000000099",
                "trajectoryId": "traj-auto",
                "steps": [
                    {
                        "type": "CORTEX_STEP_TYPE_RUN_COMMAND",
                        "status": "CORTEX_STEP_STATUS_DONE",
                        "metadata": {
                            "preToolHookResults": [{
                                "decision": "auto_approve",
                                "reason": "Read-only inspection."
                            }]
                        }
                    }
                ],
                "generatorMetadata": [{
                    "stepIndices": [0],
                    "chatModel": {
                        "model": "MODEL_PLACEHOLDER_M73",
                        "usage": {
                            "model": "MODEL_GOOGLE_GEMINI_2_5_FLASH",
                            "inputTokens": "100",
                            "outputTokens": "10"
                        }
                    }
                }]
            }
        });
        let child = json!({
            "trajectory": {
                "steps": [{
                    "type": "CORTEX_STEP_TYPE_GENERIC",
                    "status": "CORTEX_STEP_STATUS_WAITING",
                    "metadata": {
                        "preToolHookResults": [{
                            "decision": "ask",
                            "reason": "Deletes external file."
                        }]
                    }
                }]
            }
        });
        let reading = collect_context_stats(
            &status,
            "Gemini 3.6 Flash (Low)",
            None,
            &traj,
            &[("child-1".to_owned(), child)],
            false,
        );
        assert_eq!(
            reading.total_usage.as_ref().and_then(|u| u.input),
            Some(100)
        );
        assert_eq!(
            reading.total_usage.as_ref().and_then(|u| u.output),
            Some(10)
        );
        assert!(reading.notes.iter().any(|note| {
            note.contains("2 Auto safety-model checks") && note.contains("PolicyGuardian")
        }));
    }

    #[test]
    fn side_context_excludes_inherited_parent_usage_and_counts_side_turns_only() {
        let status = fixture_status();
        let token_base = json!({ "tokenBase": 7013 });
        let mut traj = json!({
            "trajectory": {
                "cascadeId": "00000000-0000-0000-0000-000000000201",
                "trajectoryId": "traj-side",
                "steps": [
                    {
                        "type": "CORTEX_STEP_TYPE_USER_INPUT",
                        "status": "CORTEX_STEP_STATUS_DONE",
                        "userInput": { "userResponse": "Remember PEAR-612 and run check." }
                    },
                    {
                        "type": "CORTEX_STEP_TYPE_RUN_COMMAND",
                        "status": "CORTEX_STEP_STATUS_DONE",
                        "metadata": {
                            "preToolHookResults": [{
                                "decision": "auto_approve",
                                "reason": "Parent read-only check."
                            }]
                        }
                    },
                    {
                        "type": "CORTEX_STEP_TYPE_PLANNER_RESPONSE",
                        "status": "CORTEX_STEP_STATUS_DONE",
                        "plannerResponse": { "response": "ACK PEAR-612" }
                    },
                    {
                        "type": "CORTEX_STEP_TYPE_SYSTEM_MESSAGE",
                        "status": "CORTEX_STEP_STATUS_DONE",
                        "systemMessage": {
                            "message": "Above is the conversation history from the parent conversation; what follows is a side question (/btw).",
                            "eventType": "side_question_boundary"
                        }
                    }
                ],
                "generatorMetadata": [
                    {
                        "stepIndices": [1, 2],
                        "chatModel": {
                            "model": "MODEL_PLACEHOLDER_M73",
                            "timeToFirstToken": "2.859s",
                            "usage": {
                                "model": "MODEL_PLACEHOLDER_M73",
                                "inputTokens": "15012",
                                "outputTokens": "63",
                                "responseOutputTokens": "63",
                                "cacheReadTokens": "10771"
                            },
                            "chatStartMetadata": {
                                "checkpointIndex": -1,
                                "contextWindowMetadata": {
                                    "maxContextTokens": 256000,
                                    "estimatedTokensUsed": 18435
                                }
                            }
                        }
                    }
                ]
            },
            "status": "CASCADE_RUN_STATUS_IDLE"
        });

        let side_start = side_start_step(&traj, None, true);
        assert_eq!(side_start, Some(4));

        // Before the side runs any turn of its own, parent usage, messages, tools, and safety checks must not leak in.
        let before = collect_context_stats_from(
            &status,
            "Gemini 3.6 Flash (Low)",
            Some(&token_base),
            &traj,
            &[],
            false,
            side_start,
        );
        assert_eq!(before.last_usage, None);
        assert_eq!(before.total_usage, None);
        assert_eq!(before.message_count, Some(0));
        assert_eq!(before.tool_call_count, Some(0));
        assert_eq!(before.compaction_count, Some(0));
        assert_eq!(before.used_tokens, Some(7013));
        assert!(!before.compact_supported);
        assert!(before.notes.is_empty());

        // Side Turn 1 runs at steps 4..=5.
        traj["trajectory"]["steps"].as_array_mut().unwrap().extend([
            json!({
                "type": "CORTEX_STEP_TYPE_USER_INPUT",
                "status": "CORTEX_STEP_STATUS_DONE",
                "userInput": { "userResponse": "What codeword?" }
            }),
            json!({
                "type": "CORTEX_STEP_TYPE_PLANNER_RESPONSE",
                "status": "CORTEX_STEP_STATUS_DONE",
                "plannerResponse": { "response": "PEAR-612" }
            }),
        ]);
        traj["trajectory"]["generatorMetadata"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "stepIndices": [5],
                "chatModel": {
                    "model": "MODEL_PLACEHOLDER_M73",
                    "timeToFirstToken": "2.952s",
                    "usage": {
                        "model": "MODEL_PLACEHOLDER_M73",
                        "inputTokens": "13895",
                        "outputTokens": "6",
                        "responseOutputTokens": "6"
                    },
                    "chatStartMetadata": {
                        "checkpointIndex": -1,
                        "contextWindowMetadata": {
                            "maxContextTokens": 256000,
                            "estimatedTokensUsed": 19535,
                            "tokenBreakdown": {
                                "totalTokens": 19535,
                                "groups": [
                                    {
                                        "name": "System Prompt",
                                        "type": "TOKEN_TYPE_SYSTEM_PROMPT",
                                        "numTokens": 6200
                                    },
                                    {
                                        "name": "Tools",
                                        "type": "TOKEN_TYPE_TOOLS",
                                        "numTokens": 13086
                                    },
                                    {
                                        "name": "Chat Messages",
                                        "type": "TOKEN_TYPE_CHAT_MESSAGES",
                                        "numTokens": 249,
                                        "children": [
                                            {"name": "0: USER_INPUT", "numTokens": 90},
                                            {"name": "1: RUN_COMMAND", "numTokens": 50},
                                            {"name": "2: PLANNER_RESPONSE", "numTokens": 45},
                                            {"name": "4: USER_INPUT", "numTokens": 64}
                                        ]
                                    }
                                ]
                            }
                        }
                    }
                }
            }));

        let after_t1 = collect_context_stats_from(
            &status,
            "Gemini 3.6 Flash (Low)",
            Some(&token_base),
            &traj,
            &[],
            false,
            side_start,
        );
        assert_eq!(after_t1.used_tokens, Some(19535));
        assert_eq!(
            after_t1.last_usage.as_ref().and_then(|u| u.input),
            Some(13895)
        );
        assert_eq!(after_t1.last_usage.as_ref().and_then(|u| u.output), Some(6));
        assert_eq!(
            after_t1.total_usage.as_ref().and_then(|u| u.input),
            Some(13895)
        );
        assert_eq!(
            after_t1.total_usage.as_ref().and_then(|u| u.output),
            Some(6)
        );
        assert_eq!(
            after_t1.total_usage.as_ref().and_then(|u| u.cache_read),
            None
        );
        assert_eq!(after_t1.message_count, Some(2));
        assert_eq!(after_t1.tool_call_count, Some(0));
        assert!(after_t1.notes.is_empty());
    }
}
