//! Bounding what a tool consumed or produced before it enters the transcript.
//!
//! Every byte an adapter puts in a `ToolDetail` is journaled, snapshotted and
//! replayed, and one session journal holds at most 16 MiB. These limits keep a
//! long session's tool history inside that budget while leaving enough of each
//! command, diff and result to read.

use serde_json::Value;
use synchord_protocol::ToolText;

/// Command output, keeping the start (what ran) and the end (how it finished).
pub(crate) const COMMAND_OUTPUT_LIMIT: usize = 16 * 1024;
/// One file's diff.
pub(crate) const FILE_DIFF_LIMIT: usize = 64 * 1024;
/// Every diff in one tool call together.
pub(crate) const FILE_DIFF_BUDGET: usize = 256 * 1024;
/// One aggregated turn diff, below the journal event limit even after escaping.
pub(crate) const TURN_DIFF_LIMIT: usize = 128 * 1024;
/// Files listed in one tool call.
pub(crate) const FILE_CHANGES_MAX: usize = 500;
/// Tool arguments, results and other free text.
pub(crate) const TEXT_LIMIT: usize = 8 * 1024;
/// One plan entry.
pub(crate) const PLAN_ENTRY_LIMIT: usize = 2 * 1024;
/// Plan entries in one update.
pub(crate) const PLAN_ENTRIES_MAX: usize = 64;

/// Incremental command output with the same head/tail budget as a final item.
/// Never retain the full stream, even when a command runs for hours.
#[derive(Clone, Debug, Default)]
pub(crate) struct CommandOutput {
    head: String,
    tail: String,
    head_full: bool,
    bytes: u64,
}

impl CommandOutput {
    pub(crate) fn push(&mut self, mut delta: &str) {
        self.bytes = self.bytes.saturating_add(delta.len() as u64);
        if !self.head_full {
            let remaining = COMMAND_OUTPUT_LIMIT / 4 - self.head.len();
            let end = floor_boundary(delta, remaining.min(delta.len()));
            self.head.push_str(&delta[..end]);
            delta = &delta[end..];
            self.head_full = !delta.is_empty() || self.head.len() == COMMAND_OUTPUT_LIMIT / 4;
        }
        let limit = COMMAND_OUTPUT_LIMIT - self.head.len();
        if delta.len() >= limit {
            self.tail.clear();
            self.tail
                .push_str(&delta[ceil_boundary(delta, delta.len() - limit)..]);
        } else {
            self.tail.push_str(delta);
            if self.tail.len() > limit {
                let start = ceil_boundary(&self.tail, self.tail.len() - limit);
                self.tail.drain(..start);
            }
        }
    }

    pub(crate) fn snapshot(&self) -> Option<ToolText> {
        if self.bytes == 0 {
            return None;
        }
        let omitted = self
            .bytes
            .saturating_sub((self.head.len() + self.tail.len()) as u64);
        Some(ToolText {
            text: format!(
                "{}{}{}",
                self.head,
                if omitted > 0 { "\n…\n" } else { "" },
                self.tail
            ),
            output_readable: false,
            omitted_bytes: (omitted > 0).then_some(omitted),
        })
    }
}

/// Keep the first quarter and the last three quarters of `limit`, dropping the
/// middle, so neither the start of a command's output nor its final error is
/// lost.
pub(crate) fn head_and_tail(text: &str, limit: usize) -> ToolText {
    if text.len() <= limit {
        return complete(text);
    }
    let head_end = floor_boundary(text, limit / 4);
    let tail_start = ceil_boundary(text, text.len() - (limit - limit / 4));
    ToolText {
        text: format!("{}\n…\n{}", &text[..head_end], &text[tail_start..]),
        output_readable: false,
        omitted_bytes: Some((tail_start - head_end) as u64),
    }
}

/// Keep the start of `text`: diffs and arguments read top-down.
pub(crate) fn head(text: &str, limit: usize) -> ToolText {
    if text.len() <= limit {
        return complete(text);
    }
    let end = floor_boundary(text, limit);
    ToolText {
        text: text[..end].to_owned(),
        output_readable: false,
        omitted_bytes: Some((text.len() - end) as u64),
    }
}

/// A JSON value as readable text, bounded. A string is shown bare; null and
/// the empty string are nothing to show.
pub(crate) fn json(value: &Value, limit: usize) -> Option<ToolText> {
    match value {
        Value::Null => None,
        Value::String(text) if text.is_empty() => None,
        Value::String(text) => Some(head(text, limit)),
        other => serde_json::to_string_pretty(other)
            .ok()
            .map(|text| head(&text, limit)),
    }
}

/// The same, but an empty object or array is also nothing to show.
///
/// An approval card reading `{}` is worse than no card: it looks like the tool
/// was described when it was not. `json` keeps its own behaviour, because a
/// completed MCP call that really was given `{}` is a fact about that call.
pub(crate) fn json_described(value: &Value, limit: usize) -> Option<ToolText> {
    match value {
        Value::Object(fields) if fields.is_empty() => None,
        Value::Array(items) if items.is_empty() => None,
        other => json(other, limit),
    }
}

/// An Agent's sentence about what a command is for.
pub(crate) const DESCRIPTION_LIMIT: usize = 512;

/// An Agent's own sentence about what a command is for, on one line and
/// bounded; nothing when it gave none.
pub(crate) fn description(text: Option<&str>) -> Option<String> {
    let line = text?.split_whitespace().collect::<Vec<_>>().join(" ");
    (!line.is_empty()).then(|| truncate_line(&line, DESCRIPTION_LIMIT))
}

/// Shorten one line of text, marking the cut.
pub(crate) fn truncate_line(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    format!("{}…", &text[..floor_boundary(text, limit)])
}

fn complete(text: &str) -> ToolText {
    ToolText {
        text: text.to_owned(),
        output_readable: false,
        omitted_bytes: None,
    }
}

fn floor_boundary(text: &str, mut index: usize) -> usize {
    if index >= text.len() {
        return text.len();
    }
    while !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn ceil_boundary(text: &str, mut index: usize) -> usize {
    while index < text.len() && !text.is_char_boundary(index) {
        index += 1;
    }
    index
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streamed_output_matches_one_complete_string_and_keeps_counting() {
        let chunks = [
            "START\n".to_owned(),
            "日志🌱\n".repeat(15_000),
            "\nFINAL ERROR".to_owned(),
        ];
        let mut stream = CommandOutput::default();
        assert!(stream.snapshot().is_none());
        for chunk in &chunks {
            stream.push(chunk);
        }
        let complete = chunks.concat();
        let output = stream.snapshot().unwrap();
        assert!(output.text.starts_with("START\n"));
        assert!(output.text.ends_with("FINAL ERROR"));
        assert_eq!(
            output.text.len() as u64 - "\n…\n".len() as u64 + output.omitted_bytes.unwrap(),
            complete.len() as u64
        );
        assert!(output.text.len() <= COMMAND_OUTPUT_LIMIT + "\n…\n".len());
        stream.push("\nNEXT");
        assert!(stream.snapshot().unwrap().text.ends_with("\nNEXT"));
    }

    #[test]
    fn streamed_output_never_drops_a_character_at_chunk_boundaries() {
        let mut stream = CommandOutput::default();
        for _ in 0..1_400 {
            stream.push("错");
        }
        assert_eq!(stream.snapshot().unwrap().text, "错".repeat(1_400));
        assert_eq!(stream.snapshot().unwrap().omitted_bytes, None);
        for _ in 0..10_000 {
            stream.push("🌱");
        }
        let output = stream.snapshot().unwrap();
        let retained = output.text.replace("\n…\n", "");
        assert!(retained.chars().all(|c| c == '错' || c == '🌱'));
        assert_eq!(
            retained.len() as u64 + output.omitted_bytes.unwrap(),
            4_200 + 40_000
        );
    }

    #[test]
    fn text_within_the_limit_is_kept_whole() {
        let bounded = head_and_tail("ok\n", 16);
        assert_eq!(bounded.text, "ok\n");
        assert_eq!(bounded.omitted_bytes, None);
    }

    #[test]
    fn long_output_keeps_its_start_and_its_end() {
        let output = format!("START{}END", "x".repeat(10_000));
        let bounded = head_and_tail(&output, 1_000);
        assert!(bounded.text.starts_with("START"));
        assert!(bounded.text.ends_with("END"));
        let kept = bounded.text.len() - "\n…\n".len();
        assert_eq!(
            kept as u64 + bounded.omitted_bytes.unwrap(),
            output.len() as u64
        );
    }

    #[test]
    fn bounding_never_splits_a_character() {
        // Three bytes each, so no limit below lands on a boundary by luck.
        let text = "错".repeat(1_000);
        for limit in [1, 2, 4, 100, 1_001] {
            let head = head(&text, limit);
            assert!(head.text.chars().all(|c| c == '错'), "limit {limit}");
            let both = head_and_tail(&text, limit);
            assert!(
                both.text
                    .chars()
                    .all(|c| c == '错' || c == '…' || c == '\n')
            );
        }
    }

    #[test]
    fn json_shows_strings_bare_and_structures_readably() {
        assert!(json(&Value::Null, 100).is_none());
        assert!(json(&Value::String(String::new()), 100).is_none());
        assert_eq!(json(&Value::String("q".into()), 100).unwrap().text, "q");
        let pretty = json(&serde_json::json!({"a": 1}), 100).unwrap().text;
        assert_eq!(pretty, "{\n  \"a\": 1\n}");
    }

    #[test]
    fn a_long_line_is_cut_and_marked() {
        assert_eq!(truncate_line("short", 10), "short");
        assert_eq!(truncate_line("abcdefghij", 4), "abcd…");
    }
}
