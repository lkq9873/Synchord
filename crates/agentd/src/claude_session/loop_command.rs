//! Claude Code's `/loop` onto Synchord's scheduler: a `/loop` typed in a
//! Claude Code conversation becomes a same-conversation scheduled prompt instead of Claude's own in-process loop, which
//! dies with its process and bills outside Synchord's run ledger.
//!
//! What `/loop` accepts was measured on the installed 2.1.300 (its bundled
//! `loop` skill, `initialize`'s `[interval] [prompt]` hint): rule 1, a
//! leading token `^\d+[smhd]$` is the interval and the rest the prompt;
//! rule 2, a trailing `every <N><unit>` or `every <N> <unit-word>` clause
//! is the interval; rule 3, no interval means the model self-paces
//! dynamically (ScheduleWakeup, clamped to 60–3600 s). An empty prompt
//! shows usage (or runs a `loop.md`/autonomous default). The prompt may
//! be a slash command (`/loop 5m /foo`).
//!
//! Mapping: rules 1–2 with a plain-text prompt become an elapsed
//! interval (`every_seconds`, minimum 60 s; seconds under a minute round
//! up to 60, as Claude's own cron conversion ceils them to the nearest
//! minute). Rule 3 has no fixed cadence to map, an interval alone has
//! no prompt of ours, and slash-command content is refused by the
//! scheduler by design — those forms forward to Claude Code verbatim,
//! as do intervals beyond the scheduler's 60 s–365 days.

use synchord_protocol::{SessionEventKind, TurnId, TurnStatus};

use super::ClaudeSession;

/// A parsed `/loop` argument, mapped where Synchord's scheduler can
/// carry it faithfully.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum LoopMapping {
    Schedule {
        every_seconds: u32,
        prompt: String,
    },
    /// Claude Code runs this form itself (dynamic pacing, its
    /// `loop.md`/autonomous default, or a slash-command prompt).
    Forward,
}

const MAX_EVERY_SECONDS: u64 = 31_536_000;

fn unit_seconds(count: u64, unit: char) -> Option<u64> {
    let factor = match unit {
        's' => 1,
        'm' => 60,
        'h' => 3_600,
        'd' => 86_400,
        _ => return None,
    };
    count.checked_mul(factor)
}

/// A `<count><unit>` token, Claude's rule-1/rule-2 interval spelling.
fn compact_interval(token: &str) -> Option<u64> {
    let unit = token.chars().last()?;
    if !matches!(unit, 's' | 'm' | 'h' | 'd') {
        return None;
    }
    let count: u64 = token[..token.len() - unit.len_utf8()].parse().ok()?;
    unit_seconds(count, unit)
}

fn word_interval(count: u64, word: &str) -> Option<u64> {
    let unit = match word.to_ascii_lowercase().as_str() {
        "second" | "seconds" | "sec" | "secs" => 's',
        "minute" | "minutes" | "min" | "mins" => 'm',
        "hour" | "hours" | "hr" | "hrs" => 'h',
        "day" | "days" => 'd',
        _ => return None,
    };
    unit_seconds(count, unit)
}

/// The interval in seconds, as the scheduler accepts it: at least a
/// minute (Claude's fixed mode ceils sub-minute intervals to the nearest
/// minute), at most the scheduler's year.
fn mappable(seconds: u64) -> Option<u32> {
    if seconds == 0 || seconds > MAX_EVERY_SECONDS {
        return None;
    }
    u32::try_from(seconds.max(60)).ok()
}

fn schedule(seconds: u64, prompt: &str) -> LoopMapping {
    let prompt = prompt.trim();
    // Scheduled content is text; a slash command is Claude's to run.
    if prompt.is_empty() || prompt.starts_with('/') {
        return LoopMapping::Forward;
    }
    match mappable(seconds) {
        Some(every_seconds) => LoopMapping::Schedule {
            every_seconds,
            prompt: prompt.to_owned(),
        },
        None => LoopMapping::Forward,
    }
}

pub(crate) fn map_loop(argument: &str) -> LoopMapping {
    let argument = argument.trim();
    if argument.is_empty() {
        return LoopMapping::Forward;
    }
    // Rule 1: a leading interval token.
    let mut parts = argument.splitn(2, char::is_whitespace);
    let first = parts.next().unwrap_or_default();
    if let Some(seconds) = compact_interval(first) {
        return schedule(seconds, parts.next().unwrap_or_default());
    }
    // Rule 2: a trailing "every" clause. Only a time expression after
    // "every" counts ("check every PR" stays dynamic, as Claude reads it).
    let lower = argument.to_ascii_lowercase();
    let mut search = lower.len();
    while let Some(at) = lower[..search].rfind("every") {
        let bounded = (at == 0 || lower.as_bytes()[at - 1].is_ascii_whitespace())
            && lower
                .as_bytes()
                .get(at + "every".len())
                .is_some_and(u8::is_ascii_whitespace);
        if bounded {
            let tail = argument[at + "every".len()..].trim();
            let tokens: Vec<&str> = tail.split_whitespace().collect();
            let seconds = match tokens.as_slice() {
                [one] => compact_interval(one),
                [count, word] => count
                    .parse::<u64>()
                    .ok()
                    .and_then(|n| word_interval(n, word)),
                _ => None,
            };
            if let Some(seconds) = seconds {
                return schedule(seconds, &argument[..at]);
            }
        }
        if at == 0 {
            break;
        }
        search = at;
    }
    // Rule 3: no interval — Claude self-paces; nothing fixed to map.
    LoopMapping::Forward
}

/// The `/loop` a person asked for, as its argument: typed (`/loop 10m
/// ...`), or chosen as a skill -- Claude Code 2.1.30x reports `loop` among
/// its skills, and the composer sends a chosen skill's name apart from its
/// words, which are then the argument (that form went past the scheduler to Claude Code's own loop).
pub(crate) fn requested(prompt: &str, skill: Option<&str>) -> Option<String> {
    if matches!(
        crate::session::slash_command_name(prompt),
        Some("loop" | "proactive")
    ) {
        return Some(crate::session::command_argument(prompt).to_owned());
    }
    skill
        .filter(|name| matches!(*name, "loop" | "proactive"))
        .map(|_| prompt.trim().to_owned())
}

/// The cadence as a person reads it, for the confirmation.
pub(crate) fn describe_interval(every_seconds: u32) -> String {
    let seconds = u64::from(every_seconds);
    let (count, unit) = if seconds % 86_400 == 0 {
        (seconds / 86_400, "day")
    } else if seconds % 3_600 == 0 {
        (seconds / 3_600, "hour")
    } else if seconds % 60 == 0 {
        (seconds / 60, "minute")
    } else {
        (seconds, "second")
    };
    format!("{count} {unit}{}", if count == 1 { "" } else { "s" })
}

impl ClaudeSession {
    /// The `/loop` setup turn: it never reaches Claude Code. The schedule
    /// is already created; this records what was asked and what stands.
    /// Recorded as asked: the words typed, or a chosen skill's and its own.
    pub(crate) async fn start_loop_turn(
        &self,
        prompt: String,
        skill: Option<synchord_protocol::SkillInvocation>,
        text: String,
    ) -> Result<TurnId, String> {
        let turn_id = self.begin_turn(prompt, Vec::new(), skill, None).await?;
        self.emit(
            Some(turn_id.clone()),
            SessionEventKind::CommandOutput { text },
        )
        .await;
        self.finish_turn_locked(&turn_id, TurnStatus::Completed, "client_command".to_owned())
            .await;
        Ok(turn_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scheduled(argument: &str) -> (u32, String) {
        match map_loop(argument) {
            LoopMapping::Schedule {
                every_seconds,
                prompt,
            } => (every_seconds, prompt),
            LoopMapping::Forward => panic!("{argument:?} should map"),
        }
    }

    #[test]
    fn a_loop_is_asked_for_typed_or_as_the_chosen_skill() {
        assert_eq!(requested("/loop 10m check", None), Some("10m check".into()));
        assert_eq!(
            requested(" 10m check ", Some("loop")),
            Some("10m check".into())
        );
        assert_eq!(requested("check", Some("review")), None);
        assert_eq!(requested("10m check", None), None);
    }

    #[test]
    fn leading_and_trailing_intervals_map() {
        assert_eq!(
            scheduled("5m check the deploy"),
            (300, "check the deploy".into())
        );
        assert_eq!(
            scheduled("1h review the queue"),
            (3_600, "review the queue".into())
        );
        assert_eq!(
            scheduled("2d tidy the board"),
            (172_800, "tidy the board".into())
        );
        assert_eq!(
            scheduled("check the deploy every 20m"),
            (1_200, "check the deploy".into())
        );
        assert_eq!(
            scheduled("run tests every 5 minutes"),
            (300, "run tests".into())
        );
        assert_eq!(
            scheduled("poll status every 2 hours"),
            (7_200, "poll status".into())
        );
        // Sub-minute ceils to a minute, as Claude's cron conversion does.
        assert_eq!(
            scheduled("30s ping the service"),
            (60, "ping the service".into())
        );
        assert_eq!(
            scheduled("90s ping the service"),
            (90, "ping the service".into())
        );
    }

    #[test]
    fn unmappable_forms_forward() {
        // Dynamic pacing has no fixed cadence.
        assert_eq!(map_loop("check the deploy"), LoopMapping::Forward);
        assert_eq!(map_loop("check every PR"), LoopMapping::Forward);
        // Nothing, or an interval alone: Claude's usage / loop.md default.
        assert_eq!(map_loop(""), LoopMapping::Forward);
        assert_eq!(map_loop("5m"), LoopMapping::Forward);
        assert_eq!(map_loop("every 5m"), LoopMapping::Forward);
        // Slash-command content is the scheduler's refusal, so Claude's.
        assert_eq!(map_loop("5m /babysit-prs"), LoopMapping::Forward);
        assert_eq!(map_loop("/review every 5m"), LoopMapping::Forward);
        // Outside the scheduler's interval bounds.
        assert_eq!(map_loop("0m check"), LoopMapping::Forward);
        assert_eq!(map_loop("400d check"), LoopMapping::Forward);
    }

    #[test]
    fn intervals_read_back() {
        assert_eq!(describe_interval(60), "1 minute");
        assert_eq!(describe_interval(300), "5 minutes");
        assert_eq!(describe_interval(3_600), "1 hour");
        assert_eq!(describe_interval(90), "90 seconds");
        assert_eq!(describe_interval(172_800), "2 days");
    }
}
