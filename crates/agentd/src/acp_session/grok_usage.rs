//! Per-prompt token counts Grok Build reports, summed for a scheduled run.
//!
//! Measured 2026-10-17 on `grok 1.0.62 (1474f9cbdd91)`, `grok-4.5` at `low`,
//! two prompts in a scratch repository. Each prompt reports its own tokens
//! twice, with the same numbers: `_x.ai/session_notification`
//! `turn_completed.usage`, and the `session/prompt` result's `_meta.usage`.
//! `totalTokens` equals `inputTokens` plus `outputTokens`. Cached reads are
//! part of the input, and reasoning is part of the output. A second prompt's
//! object was that prompt alone (15,512), not the session sum in `usage.json`
//! (30,973). `costUsdTicks` is Grok's own price figure: its 1.0.77 docs say
//! the field is 10^10 ticks per USD (divide by `1e10` for dollars). The
//! context reading stores that as the last prompt's estimate. It is not a
//! measured subscription debit.
//!
//! The bare `_meta.totalTokens` on that result, and the same field on
//! `session/update`, is a different number (15,469 against a usage total of
//! 15,461 on the first prompt). It is not spend. `response_completed.usage`
//! is one model call in snake_case, with uncached input separate from
//! `cache_read_input_tokens`, and has no total. The prompt aggregate is the
//! camelCase `usage` object. `_x.ai/session/info` `context` is occupancy, not
//! this counter.
//!
//! The scheduler subtracts a cumulative baseline from the cumulative reading
//! attributed to its turn. Grok's report is the prompt's own tokens, so this
//! process adds each prompt once. Zero until the first report is a real
//! baseline: the next report does not include earlier prompts this process
//! did not see.

use std::collections::VecDeque;

use serde_json::Value;
use synchord_protocol::{ContextCost, ContextTokens, TurnId, UsageCounts};

/// Grok's own scale, from the 1.0.77 binary: `costUsdTicks` is 10^10 ticks per USD.
const TICKS_PER_USD: f64 = 10_000_000_000.0;

/// Prompt ids already added. A prompt is reported twice; the second is not spend.
const SEEN_KEPT: usize = 64;
/// Turn snapshots kept. The scheduler reads the turn it just finished.
const TURNS_KEPT: usize = 16;

#[derive(Clone, Debug)]
pub(super) struct Spend {
    cumulative: UsageCounts,
    seen: VecDeque<String>,
    turns: VecDeque<(TurnId, UsageCounts)>,
}

impl Default for Spend {
    fn default() -> Self {
        Self {
            cumulative: UsageCounts {
                tokens: 0,
                input: Some(0),
                cached: Some(0),
                cache_writes: None,
                output: Some(0),
                reasoning: Some(0),
            },
            seen: VecDeque::new(),
            turns: VecDeque::new(),
        }
    }
}

impl Spend {
    pub(super) fn cumulative(&self) -> UsageCounts {
        self.cumulative.clone()
    }

    pub(super) fn for_turn(&self, turn: &TurnId) -> Option<UsageCounts> {
        self.turns
            .iter()
            .rev()
            .find(|(id, _)| id == turn)
            .map(|(_, counts)| counts.clone())
    }

    /// Add `usage` for `prompt_id` onto `turn`. A prompt id already added is
    /// left as it was: the notification and the prompt result carry one spend.
    /// `true` is the first time this prompt was counted.
    pub(super) fn observe(&mut self, prompt_id: &str, turn: &TurnId, usage: UsageCounts) -> bool {
        if prompt_id.is_empty() || self.seen.iter().any(|seen| seen == prompt_id) {
            return false;
        }
        let Some(cumulative) = add(&self.cumulative, &usage) else {
            return false;
        };
        self.cumulative = cumulative.clone();
        if self.seen.len() >= SEEN_KEPT {
            self.seen.pop_front();
        }
        self.seen.push_back(prompt_id.to_owned());
        if let Some((_, counts)) = self.turns.iter_mut().find(|(id, _)| id == turn) {
            *counts = cumulative;
            return true;
        }
        if self.turns.len() >= TURNS_KEPT {
            self.turns.pop_front();
        }
        self.turns.push_back((turn.clone(), cumulative));
        true
    }
}

fn add(sum: &UsageCounts, delta: &UsageCounts) -> Option<UsageCounts> {
    Some(UsageCounts {
        tokens: sum.tokens.checked_add(delta.tokens)?,
        input: add_part(sum.input, delta.input),
        cached: add_part(sum.cached, delta.cached),
        cache_writes: add_part(sum.cache_writes, delta.cache_writes),
        output: add_part(sum.output, delta.output),
        reasoning: add_part(sum.reasoning, delta.reasoning),
    })
}

fn add_part(sum: Option<u64>, part: Option<u64>) -> Option<u64> {
    match (sum, part) {
        (Some(before), Some(add)) => before.checked_add(add),
        _ => None,
    }
}

fn count(usage: &Value) -> Option<UsageCounts> {
    let tokens = usage.get("totalTokens").and_then(Value::as_u64)?;
    let input = usage.get("inputTokens").and_then(Value::as_u64);
    let output = usage.get("outputTokens").and_then(Value::as_u64);
    if let (Some(input), Some(output)) = (input, output)
        && input.checked_add(output) != Some(tokens)
    {
        return None;
    }
    Some(UsageCounts {
        tokens,
        input,
        cached: usage.get("cachedReadTokens").and_then(Value::as_u64),
        cache_writes: None,
        output,
        reasoning: usage.get("reasoningTokens").and_then(Value::as_u64),
    })
}

/// `turn_completed.usage`. A `response_completed` body has no `totalTokens`.
pub(super) fn turn_usage(update: &Value) -> Option<UsageCounts> {
    count(update.get("usage")?)
}

/// The camelCase prompt aggregate, whether it arrived on the notification or
/// under `_meta.usage`.
pub(super) fn usage_counts(usage: &Value) -> Option<UsageCounts> {
    count(usage)
}

/// This prompt's own tokens and, when Grok sent ticks, its own price estimate.
///
/// `cost` is absent when `costUsdTicks` is absent or `costIsPartial` is not a
/// boolean. A missing tick count is not zero. `estimated` stays true: the
/// figure is Grok's tick conversion, not proof of a subscription debit.
pub(super) fn last_report(usage: &Value) -> Option<(ContextTokens, Option<ContextCost>)> {
    let counts = count(usage)?;
    Some((
        ContextTokens {
            input: counts.input,
            prompt: None,
            cached_input: None,
            cache_read: counts.cached,
            cache_write: None,
            output: counts.output,
            reasoning: counts.reasoning,
            total: Some(counts.tokens),
            duration_ms: None,
        },
        cost_of(usage),
    ))
}

fn cost_of(usage: &Value) -> Option<ContextCost> {
    let ticks = usage.get("costUsdTicks")?.as_u64()?;
    let partial = match usage.get("costIsPartial") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(value)) => *value,
        Some(_) => return None,
    };
    Some(ContextCost {
        usd: ticks as f64 / TICKS_PER_USD,
        partial,
        estimated: true,
    })
}

/// `session/prompt` result `_meta.usage`, not the bare `_meta.totalTokens`.
pub(super) fn prompt_usage(response: &Value) -> Option<UsageCounts> {
    count(response.pointer("/_meta/usage")?)
}

pub(super) fn prompt_id(response: &Value) -> Option<&str> {
    response
        .pointer("/_meta/promptId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn first() -> Value {
        json!({
            "sessionUpdate": "turn_completed",
            "prompt_id": "prompt-1",
            "stop_reason": "end_turn",
            "usage": {
                "inputTokens": 15441,
                "outputTokens": 20,
                "totalTokens": 15461,
                "cachedReadTokens": 128,
                "cacheCreationTokens": 0,
                "reasoningTokens": 19,
                "modelCalls": 1,
                "costUsdTicks": 104666960,
                "numTurns": 1
            }
        })
    }

    fn second_result() -> Value {
        json!({
            "stopReason": "end_turn",
            "_meta": {
                "totalTokens": 15521,
                "inputTokens": 15495,
                "outputTokens": 17,
                "cachedReadTokens": 15360,
                "promptId": "prompt-2",
                "usage": {
                    "inputTokens": 15495,
                    "outputTokens": 17,
                    "totalTokens": 15512,
                    "cachedReadTokens": 15360,
                    "cacheCreationTokens": 0,
                    "reasoningTokens": 16,
                    "modelCalls": 1,
                    "numTurns": 1
                }
            }
        })
    }

    #[test]
    fn a_prompt_reports_its_own_tokens_and_the_outer_total_is_not_spend() {
        let counts = turn_usage(&first()).unwrap();
        assert_eq!(counts.tokens, 15461);
        assert_eq!(counts.input, Some(15441));
        assert_eq!(counts.cached, Some(128));
        assert_eq!(counts.output, Some(20));
        assert_eq!(counts.reasoning, Some(19));

        let from_result = prompt_usage(&second_result()).unwrap();
        assert_eq!(from_result.tokens, 15512);
        assert_eq!(from_result.cached, Some(15360));
        assert_eq!(prompt_id(&second_result()), Some("prompt-2"));
        assert!(turn_usage(&json!({
            "usage": {"input_tokens": 135, "output_tokens": 17, "cache_read_input_tokens": 15360}
        }))
        .is_none());
        assert!(
            turn_usage(&json!({
                "usage": {"inputTokens": 3, "outputTokens": 1, "totalTokens": 9}
            }))
            .is_none()
        );
    }

    #[test]
    fn two_prompts_sum_once_and_each_turn_keeps_the_cumulative_after_it() {
        let mut spend = Spend::default();
        assert_eq!(spend.cumulative().tokens, 0);
        let first_turn = TurnId::new();
        let second_turn = TurnId::new();
        let first_counts = turn_usage(&first()).unwrap();
        assert!(spend.observe("prompt-1", &first_turn, first_counts.clone()));
        assert!(!spend.observe("prompt-1", &first_turn, first_counts));
        spend.observe(
            "prompt-2",
            &second_turn,
            prompt_usage(&second_result()).unwrap(),
        );
        assert_eq!(spend.cumulative().tokens, 15461 + 15512);
        assert_eq!(spend.for_turn(&first_turn).unwrap().tokens, 15461);
        assert_eq!(spend.for_turn(&second_turn).unwrap().tokens, 15461 + 15512);
        assert_eq!(spend.cumulative().input, Some(15441 + 15495));
        assert_eq!(spend.cumulative().cached, Some(128 + 15360));
        assert_eq!(spend.cumulative().output, Some(20 + 17));
        assert_eq!(spend.cumulative().reasoning, Some(19 + 16));
        assert!(spend.for_turn(&TurnId::new()).is_none());
    }

    #[test]
    fn the_last_prompt_keeps_its_own_tokens_and_grok_s_tick_price() {
        let usage = json!({
            "inputTokens": 33942,
            "outputTokens": 208,
            "totalTokens": 34150,
            "cachedReadTokens": 26240,
            "cacheCreationTokens": 0,
            "reasoningTokens": 158,
            "modelCalls": 2,
            "apiDurationMs": 4830,
            "costUsdTicks": 83381600
        });
        let (tokens, cost) = last_report(&usage).unwrap();
        assert_eq!(tokens.input, Some(33942));
        assert_eq!(tokens.cache_read, Some(26240));
        assert_eq!(tokens.output, Some(208));
        assert_eq!(tokens.reasoning, Some(158));
        assert_eq!(tokens.total, Some(34150));
        assert_eq!(tokens.prompt, None);
        assert_eq!(tokens.cached_input, None);
        assert_eq!(tokens.cache_write, None);
        assert_eq!(tokens.duration_ms, None);
        let cost = cost.unwrap();
        assert_eq!(format!("{:.8}", cost.usd), "0.00833816");
        assert!(!cost.partial);
        assert!(cost.estimated);

        // Grok's own headless example: 126890500 ticks is $0.01268905.
        let documented = json!({
            "inputTokens": 1,
            "outputTokens": 1,
            "totalTokens": 2,
            "costUsdTicks": 126890500,
            "costIsPartial": false
        });
        let (_, cost) = last_report(&documented).unwrap();
        assert_eq!(format!("{:.8}", cost.unwrap().usd), "0.01268905");

        let partial = json!({
            "inputTokens": 1,
            "outputTokens": 1,
            "totalTokens": 2,
            "costUsdTicks": 126890500,
            "costIsPartial": true
        });
        assert!(last_report(&partial).unwrap().1.unwrap().partial);

        let no_price = json!({"inputTokens": 3, "outputTokens": 1, "totalTokens": 4});
        let (tokens, cost) = last_report(&no_price).unwrap();
        assert_eq!(tokens.total, Some(4));
        assert!(cost.is_none());
        assert!(
            last_report(&json!({
                "inputTokens": 3,
                "outputTokens": 1,
                "totalTokens": 9,
                "costUsdTicks": 10
            }))
            .is_none()
        );
        assert!(
            last_report(&json!({
                "inputTokens": 1,
                "outputTokens": 1,
                "totalTokens": 2,
                "costUsdTicks": 10,
                "costIsPartial": "yes"
            }))
            .unwrap()
            .1
            .is_none()
        );
    }
}
