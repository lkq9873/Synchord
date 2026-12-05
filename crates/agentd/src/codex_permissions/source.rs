//! Locate direct calls without serializing the Starlark file. Codex itself
//! parses and evaluates the prospective file before it is published.

use std::ops::Range;

use synchord_protocol::PermissionBehavior;

pub(super) struct Rule {
    pub(super) span: Range<usize>,
    pub(super) line: u32,
    pub(super) behavior: Option<PermissionBehavior>,
}

struct Token {
    kind: u8,
    span: Range<usize>,
    line: u32,
}

fn quoted_end(bytes: &[u8], start: usize) -> usize {
    let quote = bytes[start];
    let triple = [quote; 3];
    let delimiter = if bytes[start..].starts_with(&triple) {
        triple.as_slice()
    } else {
        &bytes[start..start + 1]
    };
    let mut end = start + delimiter.len();
    while end < bytes.len() {
        if bytes[end..].starts_with(delimiter) {
            return end + delimiter.len();
        }
        end += if bytes[end] == b'\\' { 2 } else { 1 };
    }
    bytes.len()
}

fn tokens(text: &str) -> impl Iterator<Item = Token> + '_ {
    let bytes = text.as_bytes();
    let mut cursor = 0;
    let mut line = 1;
    std::iter::from_fn(move || {
        while let Some(&byte) = bytes.get(cursor) {
            let start = cursor;
            let token_line = line;
            cursor += 1;
            let kind = match byte {
                b' ' | b'\t' | b'\r' => continue,
                b'\\'
                    if bytes[cursor..].starts_with(b"\n")
                        || bytes[cursor..].starts_with(b"\r\n") =>
                {
                    cursor += if bytes[cursor] == b'\r' { 2 } else { 1 };
                    line += 1;
                    continue;
                }
                b'#' => {
                    cursor += bytes[cursor..]
                        .iter()
                        .take_while(|&&c| c != b'\n' && c != b'\r')
                        .count();
                    b'#'
                }
                b'"' | b'\'' => {
                    cursor = quoted_end(bytes, start);
                    line += bytes[start..cursor].iter().filter(|&&c| c == b'\n').count() as u32;
                    b'"'
                }
                b'\n' => {
                    line += 1;
                    b'\n'
                }
                c if c.is_ascii_alphanumeric() || c == b'_' => {
                    cursor += bytes[cursor..]
                        .iter()
                        .take_while(|c| c.is_ascii_alphanumeric() || **c == b'_')
                        .count();
                    b'i'
                }
                c => c,
            };
            return Some(Token {
                kind,
                span: start..cursor,
                line: token_line,
            });
        }
        None
    })
}

fn bracket_depth(depth: usize, kind: u8) -> usize {
    match kind {
        b'(' | b'[' | b'{' => depth + 1,
        b')' | b']' | b'}' => depth.saturating_sub(1),
        _ => depth,
    }
}

pub(super) fn rules(text: &str) -> Vec<Rule> {
    let tokens: Vec<_> = tokens(text).filter(|token| token.kind != b'#').collect();
    let mut depth = 0;
    let mut found = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        let statement = index == 0 || tokens[index - 1].kind == b'\n';
        let column_zero = token.span.start == 0 || text.as_bytes()[token.span.start - 1] == b'\n';
        if depth == 0
            && statement
            && column_zero
            && token.kind == b'i'
            && &text[token.span.clone()] == "prefix_rule"
            && let Some(rule) = call(text, token, &tokens[index + 1..])
        {
            found.push(rule);
        }
        depth = bracket_depth(depth, token.kind);
    }
    found
}

fn call(text: &str, start: &Token, tail: &[Token]) -> Option<Rule> {
    let (open, tail) = tail.split_first()?;
    if open.kind != b'(' {
        return None;
    }
    let mut depth = 1;
    let mut argument = 0;
    // The decision is `decision=` or the second argument by position, as
    // Codex 0.171.0 reads `prefix_rule(pattern, decision, match, ...)`
    // (`codex execpolicy check`: `prefix_rule(["rm"], "forbidden")` is
    // forbidden; a third positional is `match`).
    let mut positional = 0;
    let mut behavior = Some(PermissionBehavior::Allow);
    for (index, token) in tail.iter().enumerate() {
        if depth == 1 && matches!(token.kind, b',' | b')') {
            let words = &tail[argument..index];
            if let Some(value) = decision(text, words) {
                behavior = value;
            } else if is_positional(words) {
                if positional == 1 {
                    behavior = literal(text, words);
                }
                positional += 1;
            }
            argument = index + 1;
        }
        depth = bracket_depth(depth, token.kind);
        if depth == 0 {
            return (token.kind == b')' && tail.get(index + 1).is_none_or(|t| t.kind == b'\n'))
                .then_some(Rule {
                    span: start.span.start..token.span.end,
                    line: start.line,
                    behavior,
                });
        }
    }
    None
}

fn decision(text: &str, argument: &[Token]) -> Option<Option<PermissionBehavior>> {
    let mut words = argument.iter().filter(|token| token.kind != b'\n');
    let name = words.next()?;
    if name.kind == b'*' {
        return Some(None);
    }
    if name.kind != b'i' || &text[name.span.clone()] != "decision" || words.next()?.kind != b'=' {
        return None;
    }
    let value: Vec<&Token> = words.collect();
    Some(literal_of(text, &value))
}

/// An argument given by position: not `name=value`, not `*args`, not empty.
fn is_positional(argument: &[Token]) -> bool {
    let words: Vec<&Token> = argument
        .iter()
        .filter(|token| token.kind != b'\n')
        .collect();
    match words.as_slice() {
        [] => false,
        [first, ..] if first.kind == b'*' => false,
        // `a = b` names the parameter; `a == b` is a value.
        [name, equals, rest @ ..] if name.kind == b'i' && equals.kind == b'=' => {
            rest.first().is_some_and(|next| next.kind == b'=')
        }
        _ => true,
    }
}

/// The decision a positional argument gives, when it is a literal.
fn literal(text: &str, argument: &[Token]) -> Option<PermissionBehavior> {
    let words: Vec<&Token> = argument
        .iter()
        .filter(|token| token.kind != b'\n')
        .collect();
    literal_of(text, &words)
}

/// One string literal naming a decision; anything else is computed, or not
/// a decision Codex accepts.
fn literal_of(text: &str, words: &[&Token]) -> Option<PermissionBehavior> {
    let [token] = words else {
        return None;
    };
    if token.kind != b'"' {
        return None;
    }
    match &text[token.span.clone()] {
        r#""allow""# | "'allow'" => Some(PermissionBehavior::Allow),
        r#""prompt""# | "'prompt'" => Some(PermissionBehavior::Ask),
        r#""forbidden""# | "'forbidden'" => Some(PermissionBehavior::Deny),
        _ => None,
    }
}

pub(super) fn edit(text: &str, rule: Option<Rule>, added: &str) -> String {
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let added = added.replace("\r\n", "\n").replace('\n', newline);
    let Some(rule) = rule else {
        let separator = if text.is_empty() || text.ends_with('\n') {
            ""
        } else {
            newline
        };
        return format!("{text}{separator}{added}{newline}");
    };
    let old = &text[rule.span.clone()];
    let mut next = text[..rule.span.start].to_owned();
    let mut kept_comments = tokens(&added)
        .filter(|token| token.kind == b'#')
        .map(|token| &added[token.span])
        .collect::<Vec<_>>();
    for token in tokens(old).filter(|token| token.kind == b'#') {
        let comment = &old[token.span];
        if let Some(index) = kept_comments.iter().position(|kept| *kept == comment) {
            kept_comments.swap_remove(index);
        } else {
            next.push_str(comment);
            next.push_str(newline);
        }
    }
    next.push_str(&added);
    next.push_str(&text[rule.span.end..]);
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_one_ordered_call_and_preserves_comments_and_line_endings() {
        let text = concat!(
            "# keep at top\r\n",
            "prefix_rule(pattern=['a']) # after first\r\n",
            "prefix_rule(\r\n    pattern=['b', [')', '#']], # what it matches\r\n",
            "    decision='prompt',\r\n) # after second\r\n",
            "host_executable(name='a', paths=['/path/a'])\r\n",
        );
        let mut found = rules(text).into_iter();
        let first = found.next().unwrap();
        let second = found.next().unwrap();
        assert!(found.next().is_none());
        assert_eq!(
            (first.line, first.behavior),
            (2, Some(PermissionBehavior::Allow))
        );
        assert_eq!(
            (second.line, second.behavior),
            (3, Some(PermissionBehavior::Ask))
        );
        let changed = edit(
            text,
            Some(second),
            "prefix_rule(pattern=['b'], decision='forbidden')",
        );
        assert_eq!(
            changed,
            concat!(
                "# keep at top\r\n",
                "prefix_rule(pattern=['a']) # after first\r\n",
                "# what it matches\r\n",
                "prefix_rule(pattern=['b'], decision='forbidden') # after second\r\n",
                "host_executable(name='a', paths=['/path/a'])\r\n",
            )
        );
        let removed = edit(&changed, rules(&changed).pop(), "");
        assert!(removed.contains("# what it matches\r\n # after second\r\n"));
        assert_eq!(rules(&removed).len(), 1);
    }

    #[test]
    fn does_not_target_nested_or_computed_statements() {
        let text = concat!(
            "memo = '''\nprefix_rule(pattern=['in-a-string'])\n'''\n",
            "def declare():\n    prefix_rule(pattern=['nested'])\n",
            "prefix_rule(pattern=['nested-too']) if False else None\n",
            "prefix_rule(pattern=['real'], decision=behavior)\n",
        );
        let found = rules(text);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].line, 7);
        assert_eq!(found[0].behavior, None);
    }

    // `prefix_rule` takes its arguments by position
    // too: under this file Codex 0.171.0 answers `forbidden` for `rm -rf x`
    // (`codex execpolicy check`, measured). Read as text it has no
    // `decision=`, and is listed as allowed.
    #[test]
    fn a_decision_given_by_position_is_not_listed_as_allowed() {
        let found = rules("prefix_rule([\"rm\"], \"forbidden\")\n");
        assert_eq!(found.len(), 1);
        assert_ne!(found[0].behavior, Some(PermissionBehavior::Allow));
    }

    /// Each as `codex execpolicy check` 0.171.0 answered for `rm -rf x`.
    #[test]
    fn a_decision_is_read_where_codex_reads_it() {
        let behavior = |text: &str| {
            let found = rules(text);
            assert_eq!(found.len(), 1, "{text}");
            found[0].behavior
        };
        use PermissionBehavior::{Allow, Ask, Deny};
        assert_eq!(
            behavior("prefix_rule([\"rm\"], \"forbidden\")\n"),
            Some(Deny)
        );
        assert_eq!(behavior("prefix_rule(['rm'], 'prompt')\n"), Some(Ask));
        assert_eq!(behavior("prefix_rule([\"rm\"])\n"), Some(Allow));
        assert_eq!(
            behavior("prefix_rule([\"rm\"], \"prompt\", justification=\"why\")\n"),
            Some(Ask)
        );
        assert_eq!(
            behavior("prefix_rule([\"rm\"], justification=\"why\")\n"),
            Some(Allow)
        );
        assert_eq!(
            behavior("prefix_rule(\n    [\"rm\"],\n    \"forbidden\",\n)\n"),
            Some(Deny)
        );
        assert_eq!(
            behavior("prefix_rule([\"rm\"], decision=\"forbidden\")\n"),
            Some(Deny)
        );
        // A name Codex evaluates has no literal to list.
        assert_eq!(
            behavior("D = \"forbidden\"\nprefix_rule([\"rm\"], D)\n"),
            None
        );
        // Not a decision Codex accepts: it refuses the file.
        assert_eq!(behavior("prefix_rule([\"rm\"], \"deny\")\n"), None);
    }
}
