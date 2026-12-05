//! Local slash commands (`/context`, `/status`, `/usage`, `/skills`) answered
//! inside `agentd` without starting a model turn on Antigravity's server.
use std::sync::atomic::Ordering;

use synchord_protocol::{
    AgentAuthState, AgentCreditsBalance, AgentHealth, AgentQuotaWindow, ContextTokens,
    QuotaUnavailableReason, SessionCommand, SessionContextReading, SessionEventKind, SessionSkill,
    SkillKind, TurnId, TurnStatus,
};

use super::{ServerSession, account, catalog, policy};
use crate::antigravity_server::settings;
use crate::attachments::NativeTurn;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum LocalCommand {
    Context,
    Usage,
    Credits,
    Skills,
    Feedback(String),
}

pub(super) fn parse(turn: &NativeTurn) -> Result<Option<LocalCommand>, String> {
    if !turn.allow_commands || turn.skill.is_some() {
        return Ok(None);
    }
    let trimmed = turn.prompt.trim_start();
    let Some(after_slash) = trimmed.strip_prefix('/') else {
        return Ok(None);
    };
    if after_slash.is_empty() || after_slash.starts_with(char::is_whitespace) {
        return Ok(None);
    }
    let Some(raw) = crate::session::slash_command_name(&turn.prompt) else {
        return Ok(None);
    };
    if raw.eq_ignore_ascii_case("feedback") {
        if !turn.attachments.is_empty() || !turn.images.is_empty() || !turn.files.is_empty() {
            return Err("/feedback takes no attachments.".into());
        }
        let words = crate::session::command_argument(&turn.prompt).to_owned();
        return Ok(Some(LocalCommand::Feedback(words)));
    }
    let (command, canonical) = if raw.eq_ignore_ascii_case("context") {
        (LocalCommand::Context, "context")
    } else if raw.eq_ignore_ascii_case("status") {
        (LocalCommand::Usage, "status")
    } else if raw.eq_ignore_ascii_case("usage") {
        (LocalCommand::Usage, "usage")
    } else if raw.eq_ignore_ascii_case("credits") {
        (LocalCommand::Credits, "credits")
    } else if raw.eq_ignore_ascii_case("skills") {
        (LocalCommand::Skills, "skills")
    } else {
        return Ok(None);
    };
    if !crate::session::command_argument(&turn.prompt).is_empty() {
        return Err(format!("/{canonical} takes no argument."));
    }
    if !turn.attachments.is_empty() || !turn.images.is_empty() || !turn.files.is_empty() {
        return Err(format!("/{canonical} takes no attachments."));
    }
    Ok(Some(command))
}

impl ServerSession {
    pub(super) async fn start_composer_shell(
        &self,
        turn: NativeTurn,
        command: String,
    ) -> Result<TurnId, String> {
        let id = TurnId::new();
        *self.local_turn.lock().await = Some(id.clone());
        let cancel = self.journal.composer_shell.begin(&id);
        self.emit(
            Some(id.clone()),
            SessionEventKind::TurnStarted {
                prompt: turn.display_prompt,
                attachments: Vec::new(),
                mentions: Vec::new(),
                skill: None,
                origin: turn.origin,
            },
        )
        .await;
        let session = self.clone();
        let turn = id.clone();
        tokio::spawn(async move {
            let snapshot = session.snapshot().await;
            let result = crate::composer_shell::Run {
                desktop: &session.desktop,
                snapshot: &snapshot,
                agent: synchord_protocol::AgentKind::Antigravity,
                turn: &turn,
                command: &command,
                cancel,
            }
            .execute(|event| session.emit(Some(turn.clone()), event))
            .await;
            session.journal.composer_shell.recorded().await;
            let mut local = session.local_turn.lock().await;
            if local.as_ref() == Some(&turn) {
                session
                    .emit(
                        Some(turn.clone()),
                        SessionEventKind::TurnCompleted {
                            status: result.status,
                            stop_reason: result.reason.into(),
                        },
                    )
                    .await;
                local.take();
            }
            session.journal.composer_shell.finish(&turn);
        });
        Ok(id)
    }

    pub(super) async fn start_local_turn(
        &self,
        turn: NativeTurn,
        command: LocalCommand,
    ) -> Result<TurnId, String> {
        let id = TurnId::new();
        *self.local_turn.lock().await = Some(id.clone());
        self.inputs.begin(id.clone()).await;
        self.emit(
            Some(id.clone()),
            SessionEventKind::TurnStarted {
                prompt: turn.display_prompt,
                attachments: Vec::new(),
                mentions: Vec::new(),
                skill: None,
                origin: turn.origin,
            },
        )
        .await;
        let session = self.clone();
        let returned = id.clone();
        tokio::spawn(async move {
            session.run_local_turn(id, command).await;
        });
        Ok(returned)
    }

    async fn run_local_turn(self, id: TurnId, command: LocalCommand) {
        if let LocalCommand::Feedback(words) = command {
            self.run_feedback_turn(id, words).await;
            return;
        }
        let outcome = match command {
            LocalCommand::Context => self.local_context().await,
            LocalCommand::Usage => self.local_usage().await,
            LocalCommand::Credits => self.local_credits().await,
            LocalCommand::Skills => self.local_skills().await,
            LocalCommand::Feedback(_) => unreachable!(),
        };
        // Hold the slot until TurnCompleted is journaled so an immediate follow-up
        // turn waits for the slot to clear instead of racing the snapshot.
        let mut local = self.local_turn.lock().await;
        if local.as_ref() != Some(&id) || self.closing.load(Ordering::Acquire) {
            return;
        }
        match outcome {
            Ok(text) => {
                self.emit(Some(id.clone()), SessionEventKind::CommandOutput { text })
                    .await;
                self.emit(
                    Some(id),
                    SessionEventKind::TurnCompleted {
                        status: TurnStatus::Completed,
                        stop_reason: "client_command".into(),
                    },
                )
                .await;
            }
            Err(message) => {
                self.emit(
                    Some(id.clone()),
                    SessionEventKind::ProtocolError { message },
                )
                .await;
                self.emit(
                    Some(id),
                    SessionEventKind::TurnCompleted {
                        status: TurnStatus::Failed,
                        stop_reason: "client_command_failed".into(),
                    },
                )
                .await;
            }
        }
        *local = None;
    }

    async fn local_context(&self) -> Result<String, String> {
        let reading = self.read_context().await?;
        let model = self.display_model().await;
        Ok(format_context(&model, &reading))
    }

    async fn local_usage(&self) -> Result<String, String> {
        let health = account::health().await;
        let model = self.display_model().await;
        let mode = self.mode.lock().await.clone();
        format_usage(&health, &self.version, &model, &mode)
    }

    async fn local_credits(&self) -> Result<String, String> {
        let (credits, use_ai_credits) = settings::read_credits().await?;
        Ok(format_credits(&credits, use_ai_credits))
    }

    async fn local_skills(&self) -> Result<String, String> {
        let entries: Vec<SessionSkill> = self
            .catalog()
            .await?
            .into_iter()
            .map(|entry| entry.skill.entry)
            .collect();
        Ok(format_skills(
            &catalog::controls_for(self.side_parent.is_some()),
            &entries,
        ))
    }
}

fn format_context(model: &str, reading: &SessionContextReading) -> String {
    let occupancy = match (reading.used_tokens, reading.window_tokens) {
        (Some(used), Some(window)) if window > 0 => format!(
            "{} / {} tokens ({:.1}%)",
            format_number(used),
            format_number(window),
            (used as f64 / window as f64) * 100.0
        ),
        (Some(used), _) => format!("{} tokens", format_number(used)),
        (None, Some(window)) => {
            format!(
                "not reported yet (window: {} tokens)",
                format_number(window)
            )
        }
        (None, None) => "not reported yet".to_owned(),
    };
    let mut out = format!(
        "### Antigravity context\n\n| Metric | Value |\n| --- | --- |\n| Model | {} |\n| Context occupancy | {occupancy} |\n| Messages | {} |\n| Tool calls | {} |\n| Compactions | {} |",
        escape_cell(model),
        optional_count(reading.message_count),
        optional_count(reading.tool_call_count),
        optional_count(reading.compaction_count),
    );
    if !reading.categories.is_empty() {
        out.push_str("\n\n| Category | Tokens |\n| --- | ---: |");
        for category in &reading.categories {
            let label = if category.estimated {
                format!("{} (estimated)", escape_cell(&category.label))
            } else {
                escape_cell(&category.label)
            };
            let tokens = category
                .tokens
                .map(format_number)
                .unwrap_or_else(|| "not reported".to_owned());
            out.push_str(&format!("\n| {label} | {tokens} |"));
        }
    }
    if reading.last_usage.is_some() || reading.total_usage.is_some() {
        out.push_str(
            "\n\n| Token usage | Input | Cache read | Cache write | Output | Reasoning | Total |\n| --- | ---: | ---: | ---: | ---: | ---: | ---: |",
        );
        if let Some(last) = &reading.last_usage {
            out.push_str(&format!("\n{}", usage_row("Last generation", last)));
        }
        if let Some(total) = &reading.total_usage {
            out.push_str(&format!("\n{}", usage_row("Session total", total)));
        }
    }
    if !reading.children.is_empty() {
        out.push_str("\n\n**Subagents**\n");
        for child in &reading.children {
            let summary = child
                .tokens
                .total
                .map(|total| format!("{} total tokens", format_number(total)))
                .or_else(|| match (child.tokens.input, child.tokens.output) {
                    (Some(input), Some(output)) => Some(format!(
                        "{} in / {} out",
                        format_number(input),
                        format_number(output)
                    )),
                    _ => None,
                })
                .unwrap_or_else(|| "tokens not reported".to_owned());
            out.push_str(&format!("\n- `{}` · {summary}", sanitize_inline(&child.id)));
        }
    }
    for note in &reading.notes {
        let cleaned = sanitize_line(note);
        if !cleaned.is_empty() {
            out.push_str(&format!("\n\n_{cleaned}_"));
        }
    }
    out
}

fn usage_row(label: &str, tokens: &ContextTokens) -> String {
    let cell = |value: Option<u64>| value.map_or_else(|| "—".to_owned(), format_number);
    format!(
        "| {label} | {} | {} | {} | {} | {} | {} |",
        cell(tokens.input),
        cell(tokens.cache_read.or(tokens.cached_input)),
        cell(tokens.cache_write),
        cell(tokens.output),
        cell(tokens.reasoning),
        cell(tokens.total),
    )
}

/// Formats account status and model allowances from the same `AgentHealth`
/// source as Usage & accounts, never exposing email addresses or raw auth data.
fn format_usage(
    health: &AgentHealth,
    version: &str,
    model: &str,
    mode: &str,
) -> Result<String, String> {
    if !health.available {
        return Err(health.detail.clone());
    }
    let account_label = format_account_summary(health);
    let permission = policy::choices()
        .into_iter()
        .find(|choice| choice.value == mode)
        .map_or_else(|| escape_cell(mode), |choice| escape_cell(&choice.name));
    let mut out = format!(
        "### Antigravity status and allowances\n\n| Item | Value |\n| --- | --- |\n| Account | {account_label} |\n| Transport | Antigravity language server {} |\n| Model | {} |\n| Permissions | {permission} |",
        escape_cell(version),
        escape_cell(model),
    );
    let quotas = shorter_windows_first(&health.quotas);
    if quotas.is_empty() {
        let reason = health
            .quotas_unavailable_reason
            .map(quota_unavailable_message)
            .or_else(|| (!health.detail.trim().is_empty()).then_some(health.detail.as_str()))
            .unwrap_or("No model allowances were reported.");
        out.push_str(&format!("\n\n{}", sanitize_line(reason)));
    } else {
        out.push_str(
            "\n\n| Allowance | Remaining | Used | Resets at |\n| --- | ---: | ---: | --- |",
        );
        for window in quotas {
            let label = escape_cell(&display_window_label(&window.label));
            let remaining = window
                .remaining_percent
                .map_or_else(|| "not reported".to_owned(), |p| format!("{p}%"));
            let used = window
                .used_percent
                .map_or_else(|| "not reported".to_owned(), |p| format!("{p}%"));
            let resets_at = window
                .resets_at
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map_or_else(|| "not reported".to_owned(), escape_cell);
            out.push_str(&format!(
                "\n| {label} | {remaining} | {used} | {resets_at} |"
            ));
        }
    }
    if mode == "auto" {
        out.push_str("\n\n_Auto safety-model calls: commands leaving the terminal sandbox trigger an extra server-side safety judge (PolicyGuardian) that uses server quota but is not recorded in conversation token logs or mixed into model counts._");
    }
    Ok(out)
}

fn format_credits(credits: &AgentCreditsBalance, use_ai_credits: bool) -> String {
    let plan = credits
        .plan_name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map_or_else(|| "Not reported".to_owned(), escape_cell);
    let balance = match (credits.available, credits.balance) {
        (true, Some(amount)) => format_number(amount.max(0) as u64),
        _ => "Not reported".to_owned(),
    };
    let use_when_out = if use_ai_credits { "On" } else { "Off" };
    let mut out = format!(
        "### Antigravity AI credits\n\n| Item | Value |\n| --- | --- |\n| Plan | {plan} |\n| Google One AI credits | {balance} |\n| Use AI credits when quota runs out (`useAiCredits`) | {use_when_out} |"
    );
    if let Some(min) = credits.minimum_for_usage {
        out.push_str(&format!(
            "\n| Minimum balance required | {} |",
            format_number(min.max(0) as u64)
        ));
    }
    if let Some(detail) = credits
        .detail
        .as_deref()
        .map(sanitize_line)
        .filter(|s| !s.is_empty())
    {
        out.push_str(&format!("\n\n_{detail}_"));
    }
    out
}

fn quota_unavailable_message(reason: QuotaUnavailableReason) -> &'static str {
    match reason {
        QuotaUnavailableReason::UnavailableForAuth => {
            "Plan allowances are unavailable for this sign-in."
        }
        QuotaUnavailableReason::NativeUnavailable => {
            "The server did not return an allowance summary."
        }
        QuotaUnavailableReason::NoWindows => "No model allowances were reported.",
        QuotaUnavailableReason::TimedOut => "Reading model allowances timed out.",
        QuotaUnavailableReason::OutputTooLarge => "The allowance response exceeded its size limit.",
        QuotaUnavailableReason::InvalidResponse => {
            "The server returned an invalid allowance summary."
        }
        QuotaUnavailableReason::ControlError => "Could not query model allowances.",
        QuotaUnavailableReason::ProcessFailed => {
            "The Antigravity server failed while reading allowances."
        }
    }
}

fn format_account_summary(health: &AgentHealth) -> String {
    match health.auth {
        AgentAuthState::SignedIn => {
            let method = health
                .auth_method
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let plan = health
                .subscription
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            match (method, plan) {
                (Some(method), Some(plan)) => {
                    format!("{} · {}", escape_cell(method), escape_cell(plan))
                }
                (Some(method), None) => escape_cell(method),
                (None, Some(plan)) => escape_cell(plan),
                (None, None) => "Signed in".to_owned(),
            }
        }
        AgentAuthState::SignedOut => "Not signed in".to_owned(),
        AgentAuthState::Unknown => "Not reported".to_owned(),
    }
}

fn window_hours(prefix: &str) -> Option<u32> {
    match prefix {
        "Five hour" => Some(5),
        "Seven day" | "Weekly" | "Weekly limit" => Some(168),
        _ => None,
    }
}

fn split_window_group(label: &str) -> Option<(u32, &str)> {
    let (prefix, group) = label.split_once(" · ")?;
    Some((window_hours(prefix)?, group))
}

fn shorter_windows_first(quotas: &[AgentQuotaWindow]) -> Vec<&AgentQuotaWindow> {
    let mut groups: Vec<(&str, Vec<usize>)> = Vec::new();
    for (index, quota) in quotas.iter().enumerate() {
        if let Some((_, group)) = split_window_group(&quota.label) {
            if let Some((_, indices)) = groups.iter_mut().find(|(g, _)| *g == group) {
                indices.push(index);
            } else {
                groups.push((group, vec![index]));
            }
        }
    }
    let mut ordered: Vec<&AgentQuotaWindow> = quotas.iter().collect();
    for (_, indices) in groups {
        let mut sorted: Vec<&AgentQuotaWindow> = indices.iter().map(|&i| &quotas[i]).collect();
        sorted.sort_by_key(|q| split_window_group(&q.label).map_or(u32::MAX, |(hours, _)| hours));
        for (slot, item) in indices.into_iter().zip(sorted) {
            ordered[slot] = item;
        }
    }
    ordered
}

fn display_window_label(label: &str) -> String {
    label
        .split(" · ")
        .map(|part| match part {
            "Five hour" => "5 hours",
            "Seven day" | "Weekly" | "Weekly limit" => "7 days",
            other => other,
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

fn format_skills(controls: &[SessionCommand], native: &[SessionSkill]) -> String {
    let mut command_lines = Vec::new();
    for control in controls {
        let aliases = if control.aliases.is_empty() {
            String::new()
        } else {
            let names = control
                .aliases
                .iter()
                .map(|alias| format!("`/{}`", sanitize_inline(alias)))
                .collect::<Vec<_>>()
                .join(", ");
            format!(" (alias: {names})")
        };
        let description = sanitize_line(&control.description);
        if description.is_empty() {
            command_lines.push(format!("- `/{}`{aliases}", sanitize_inline(&control.name)));
        } else {
            command_lines.push(format!(
                "- `/{}`{aliases} — {description}",
                sanitize_inline(&control.name)
            ));
        }
    }
    for item in native {
        if item.invocation.kind != SkillKind::CommandOrSkill {
            continue;
        }
        if controls.iter().any(|c| {
            c.name.eq_ignore_ascii_case(&item.invocation.name)
                || c.aliases
                    .iter()
                    .any(|a| a.eq_ignore_ascii_case(&item.invocation.name))
        }) {
            continue;
        }
        command_lines.push(format_skill_item(item, false));
    }

    let skill_lines: Vec<String> = native
        .iter()
        .filter(|item| item.invocation.kind == SkillKind::Skill)
        .filter(|item| {
            !controls.iter().any(|c| {
                c.name.eq_ignore_ascii_case(&item.invocation.name)
                    || c.aliases
                        .iter()
                        .any(|a| a.eq_ignore_ascii_case(&item.invocation.name))
            })
        })
        .map(|item| format_skill_item(item, true))
        .collect();

    let mut out = String::from("### Antigravity commands and skills\n\n#### Commands\n\n");
    out.push_str(&command_lines.join("\n"));
    out.push_str("\n\n#### Skills\n\n");
    if skill_lines.is_empty() {
        out.push_str("No skills were reported for this workspace.");
    } else {
        out.push_str(&skill_lines.join("\n"));
    }
    out
}

fn format_skill_item(item: &SessionSkill, show_origin: bool) -> String {
    let invocation = match item.input_hint.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(hint) => format!(
            "`/{} {}`",
            sanitize_inline(&item.invocation.name),
            sanitize_inline(hint)
        ),
        None => format!("`/{}`", sanitize_inline(&item.invocation.name)),
    };
    let origin = match (show_origin, item.builtin) {
        (true, Some(true)) => " · built-in",
        _ => "",
    };
    let description = sanitize_line(&item.description);
    if description.is_empty() {
        format!("- {invocation}{origin}")
    } else {
        format!("- {invocation}{origin} — {description}")
    }
}

fn optional_count(value: Option<u64>) -> String {
    value.map_or_else(|| "not reported".to_owned(), format_number)
}

fn format_number(value: u64) -> String {
    let digits = value.to_string();
    let mut formatted = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            formatted.push(',');
        }
        formatted.push(ch);
    }
    formatted
}

fn sanitize_line(text: &str) -> String {
    text.chars()
        .map(|ch| if ch == '\n' || ch == '\r' { ' ' } else { ch })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn sanitize_inline(text: &str) -> String {
    sanitize_line(text).replace('`', "'")
}

fn escape_cell(text: &str) -> String {
    sanitize_line(text).replace('|', "\\|")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attachments::NativeImage;
    use synchord_protocol::{
        AgentAccountIdentity, AgentKind, ContextCategory, ContextChildUsage, SessionId,
        SkillInvocation, SkillReference,
    };

    fn plain_turn(prompt: &str) -> NativeTurn {
        NativeTurn {
            display_prompt: prompt.to_owned(),
            prompt: prompt.to_owned(),
            attachments: Vec::new(),
            images: Vec::new(),
            files: Vec::new(),
            skill: None,
            origin: None,
            allow_commands: true,
            model_for_turn: None,
            team_context: None,
        }
    }

    #[test]
    fn parses_local_commands_and_refuses_arguments_or_attachments() {
        assert_eq!(
            parse(&plain_turn("/context")).unwrap(),
            Some(LocalCommand::Context)
        );
        assert_eq!(
            parse(&plain_turn("  /STATUS  ")).unwrap(),
            Some(LocalCommand::Usage)
        );
        assert_eq!(
            parse(&plain_turn("/usage")).unwrap(),
            Some(LocalCommand::Usage)
        );
        assert_eq!(
            parse(&plain_turn("/skills")).unwrap(),
            Some(LocalCommand::Skills)
        );
        assert_eq!(parse(&plain_turn("/compact")).unwrap(), None);
        assert_eq!(parse(&plain_turn("/plan feature")).unwrap(), None);
        assert_eq!(parse(&plain_turn("/ context")).unwrap(), None);
        assert_eq!(parse(&plain_turn("/context/path.rs")).unwrap(), None);
        assert_eq!(
            parse(&plain_turn("/context extra")).unwrap_err(),
            "/context takes no argument."
        );
        assert_eq!(
            parse(&plain_turn("/usage weekly")).unwrap_err(),
            "/usage takes no argument."
        );
        let mut with_attachment = plain_turn("/skills");
        with_attachment.images.push(NativeImage {
            media_type: "image/png".into(),
            data_base64: "AA==".into(),
        });
        assert_eq!(
            parse(&with_attachment).unwrap_err(),
            "/skills takes no attachments."
        );
    }

    #[test]
    fn status_formats_account_and_allowances_without_email_or_zero_for_missing_readings() {
        let health = AgentHealth {
            account: Some(AgentAccountIdentity {
                email: Some("private-person@example.com".into()),
                display_name: Some("Private Person".into()),
                id: Some("acct-1".into()),
            }),
            id: AgentKind::Antigravity,
            available: true,
            auth: AgentAuthState::SignedIn,
            auth_method: Some("Google account".into()),
            subscription: Some("Google AI Pro".into()),
            quotas: vec![
                AgentQuotaWindow {
                    models: None,
                    label: "Seven day · Gemini Models".into(),
                    remaining_percent: Some(91),
                    used_percent: Some(9),
                    resets_at: Some("2026-10-29T07:34:31Z".into()),
                },
                AgentQuotaWindow {
                    models: None,
                    label: "Five hour · Gemini Models".into(),
                    remaining_percent: Some(95),
                    used_percent: Some(5),
                    resets_at: Some("2026-10-25T14:00:00Z".into()),
                },
                AgentQuotaWindow {
                    models: None,
                    label: "Gemini 4 Argon".into(),
                    remaining_percent: None,
                    used_percent: None,
                    resets_at: None,
                },
            ],
            quotas_unavailable_reason: None,
            quotas_observed_at_ms: Some(1_792_880_000_000),
            detail: "Signed in".into(),
            actions: Vec::new(),
            allowance_resets: None,
        };
        let rendered =
            format_usage(&health, "2.31.0", "Gemini 4 Argon (High)", "full-access").unwrap();
        assert!(rendered.contains("| Account | Google account · Google AI Pro |"));
        assert!(rendered.contains("| Transport | Antigravity language server 2.31.0 |"));
        assert!(rendered.contains("| Permissions | Full access |"));
        assert!(!rendered.contains("private-person@example.com"));
        assert!(!rendered.contains('@'));
        let five_hour = rendered.find("5 hours · Gemini Models").unwrap();
        let seven_day = rendered.find("7 days · Gemini Models").unwrap();
        assert!(
            five_hour < seven_day,
            "shorter window should precede weekly window:\n{rendered}"
        );
        assert!(
            rendered.contains("| Gemini 4 Argon | not reported | not reported | not reported |"),
            "{rendered}"
        );
        let auto_rendered =
            format_usage(&health, "2.32.1", "Gemini 3.8 Flash (Low)", "auto").unwrap();
        assert!(
            auto_rendered.contains("| Permissions | Auto |"),
            "{auto_rendered}"
        );
        assert!(
            auto_rendered.contains("PolicyGuardian") && auto_rendered.contains("safety"),
            "{auto_rendered}"
        );
    }

    #[test]
    fn context_preserves_missing_measurements_and_compaction_estimates() {
        let reading = SessionContextReading {
            session_id: SessionId::new(),
            observed_at_unix_ms: Some(1),
            stale: false,
            unavailable_reason: None,
            used_tokens: Some(20_254),
            window_tokens: Some(256_000),
            auto_compact_tokens: None,
            auto_compact_percent: None,
            auto_compact_enabled: None,
            pressure: None,
            categories: vec![
                ContextCategory {
                    id: "system_prompt".into(),
                    label: "System prompt".into(),
                    tokens: Some(7_013),
                    kind: "used".into(),
                    estimated: false,
                    detail: None,
                },
                ContextCategory {
                    id: "user_messages".into(),
                    label: "User messages".into(),
                    tokens: Some(95),
                    kind: "used".into(),
                    estimated: true,
                    detail: None,
                },
            ],
            details: Vec::new(),
            last_usage: Some(ContextTokens {
                input: Some(14_144),
                output: Some(12),
                cache_read: Some(12_000),
                reasoning: Some(8),
                total: None,
                ..ContextTokens::default()
            }),
            total_usage: None,
            cost: None,
            credits_micros: None,
            usage_groups: Vec::new(),
            children: vec![ContextChildUsage {
                id: "child-1".into(),
                tokens: ContextTokens {
                    total: Some(512),
                    ..ContextTokens::default()
                },
            }],
            message_count: Some(2),
            tool_call_count: None,
            compaction_count: Some(1),
            compaction: None,
            compact_supported: true,
            compact_refusal: None,
            notes: vec![super::super::context::ESTIMATED_AFTER_COMPACTION_NOTE.into()],
        };
        let rendered = format_context("Gemini 3.8 Flash (Low)", &reading);
        assert!(rendered.contains("20,254 / 256,000 tokens (7.9%)"));
        assert!(rendered.contains("| Tool calls | not reported |"));
        assert!(rendered.contains("| User messages (estimated) | 95 |"));
        assert!(rendered.contains("| Last generation | 14,144 | 12,000 | — | 12 | 8 | — |"));
        assert!(rendered.contains("`child-1` · 512 total tokens"));
        assert!(rendered.contains("_Estimated after compaction · updates next turn_"));
    }

    #[test]
    fn skills_lists_commands_and_skills_without_leaking_definition_paths() {
        let session_id = SessionId::new();
        let native = vec![
            SessionSkill {
                invocation: SkillInvocation {
                    reference: SkillReference {
                        session_id: session_id.clone(),
                        id: "compact".into(),
                    },
                    name: "compact".into(),
                    kind: SkillKind::CommandOrSkill,
                    source: None,
                },
                description: "Summarize older context".into(),
                input_hint: None,
                builtin: Some(true),
            },
            SessionSkill {
                invocation: SkillInvocation {
                    reference: SkillReference {
                        session_id,
                        id: "custom-check".into(),
                    },
                    name: "custom-check".into(),
                    kind: SkillKind::Skill,
                    source: Some("/home/private-user/.agents/skills/custom-check/SKILL.md".into()),
                },
                description: "Run workspace checks".into(),
                input_hint: Some("<target>".into()),
                builtin: Some(false),
            },
        ];
        let rendered = format_skills(&catalog::controls(), &native);
        assert!(rendered.contains("`/status` (alias: `/usage`)"));
        assert!(rendered.contains("`/compact` — Summarize older context"));
        assert!(rendered.contains("`/custom-check <target>` — Run workspace checks"));
        assert!(!rendered.contains("private-user"));
        assert!(!rendered.contains("SKILL.md"));
    }
}
