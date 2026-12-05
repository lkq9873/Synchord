//! A block lead's reply as it streams: the hydra entries complete so far, so
//! each member starts as soon as the lead has written its entry, not when the
//! lead's turn ends. The streaming reply and the finished one are read the
//! same way, so an entry keeps its place whichever reading finds it.
use serde_json::{Value, json};
use synchord_protocol::{SessionEvent, SessionEventKind, TurnId, TurnStatus};

use super::{AGENTS, agent_id, agent_name};

const NOT_A_BLOCK: &str =
    "A hydra block did not hold a JSON array or object of {member, title, brief}.";
const NOT_AN_OBJECT: &str = "A hydra entry was not an object of {member, title, brief}.";
const NOT_JSON: &str = "A hydra entry was not valid JSON.";
const CUT_OFF: &str = "A hydra entry was cut off: the reply ended before it did.";
/// A reply is followed up to this much; a lead's reply is far shorter.
const MAX_REPLY_BYTES: usize = 8 * 1024 * 1024;

/// The hydra entries in `reply`, in order: every fenced block whose info
/// string is `hydra`, holding a JSON array of `{member, title, brief}` or one
/// such object (an `agent` in place of a member, and Droppy's `task` and
/// `prompt` as `title` and `brief`, read too). Each complete entry is the
/// tool's `start` arguments, or why it cannot be. `ended`: the reply is
/// whole, so a block still open is closed, and an entry still open was cut
/// off.
pub(super) fn entries(reply: &str, ended: bool) -> Vec<Result<Value, String>> {
    let mut found = Vec::new();
    let mut lines = reply.lines();
    while let Some(line) = lines.next() {
        let Some(info) = line.trim_start().strip_prefix("```") else {
            continue;
        };
        let mut body = Vec::new();
        let mut closed = ended;
        for inner in lines.by_ref() {
            if inner.trim() == "```" {
                closed = true;
                break;
            }
            body.push(inner);
        }
        if info.trim() == "hydra" {
            block(&body.join("\n"), closed, &mut found);
        }
    }
    found
}

/// One block's entries so far. `closed`: its closing fence was written, or
/// the reply ended.
fn block(body: &str, closed: bool, found: &mut Vec<Result<Value, String>>) {
    let bytes = body.as_bytes();
    let start = skip(bytes, 0, false);
    match bytes.get(start) {
        None if closed => found.push(Err(NOT_A_BLOCK.to_owned())),
        None => {}
        Some(b'[') => {
            let mut at = start + 1;
            loop {
                at = skip(bytes, at, true);
                match bytes.get(at) {
                    None | Some(b']') => break,
                    Some(_) => match value_end(bytes, at) {
                        Some(end) => {
                            found.push(item(&body[at..end]));
                            at = end;
                        }
                        None => {
                            if closed {
                                found.push(Err(CUT_OFF.to_owned()));
                            }
                            break;
                        }
                    },
                }
            }
        }
        Some(b'{') => match value_end(bytes, start) {
            Some(end) => found.push(item(&body[start..end])),
            None if closed => found.push(Err(CUT_OFF.to_owned())),
            None => {}
        },
        // Nothing else can begin a block that holds entries.
        Some(_) => found.push(Err(NOT_A_BLOCK.to_owned())),
    }
}

/// Past whitespace, and past commas too between an array's entries.
fn skip(bytes: &[u8], mut at: usize, commas: bool) -> usize {
    while let Some(byte) = bytes.get(at) {
        if !(byte.is_ascii_whitespace() || (commas && *byte == b',')) {
            break;
        }
        at += 1;
    }
    at
}

/// Where the JSON value that begins at `start` ends, once it has: an object
/// or array at its closing bracket, a string at its closing quote, anything
/// else at the separator after it. Brackets and quotes inside strings do not
/// count.
fn value_end(bytes: &[u8], start: usize) -> Option<usize> {
    let (mut depth, mut in_string, mut escaped) = (0_usize, false, false);
    for (offset, byte) in bytes[start..].iter().enumerate() {
        let at = start + offset;
        if in_string {
            if escaped {
                escaped = false;
            } else if *byte == b'\\' {
                escaped = true;
            } else if *byte == b'"' {
                in_string = false;
                if depth == 0 {
                    return Some(at + 1);
                }
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'{' | b'[' => depth += 1,
            b'}' | b']' if depth == 0 => return Some(at),
            b'}' | b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(at + 1);
                }
            }
            b',' if depth == 0 => return Some(at),
            byte if depth == 0 && offset > 0 && byte.is_ascii_whitespace() => return Some(at),
            _ => {}
        }
    }
    None
}

fn item(text: &str) -> Result<Value, String> {
    match serde_json::from_str::<Value>(text) {
        Ok(value) => entry(&value),
        Err(_) => Err(NOT_JSON.to_owned()),
    }
}

/// An entry as the tool's `start` arguments: its Agent by id, and Droppy's
/// `task` and `prompt` read as `title` and `brief`.
fn entry(item: &Value) -> Result<Value, String> {
    let text = |keys: &[&str]| {
        keys.iter()
            .find_map(|key| item.get(*key).and_then(Value::as_str))
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    if !item.is_object() {
        return Err(NOT_AN_OBJECT.to_owned());
    }
    let agent = text(&["agent"]).unwrap_or_default();
    let agent = AGENTS
        .into_iter()
        .find(|known| {
            agent.eq_ignore_ascii_case(agent_id(*known))
                || agent.eq_ignore_ascii_case(agent_name(*known))
        })
        .map_or(agent, |known| agent_id(known).to_owned());
    let mut arguments = json!({"action": "start", "agent": agent});
    if let Some(title) = text(&["title", "task"]) {
        arguments["title"] = json!(title);
    }
    if let Some(brief) = text(&["brief", "prompt"]) {
        arguments["brief"] = json!(brief);
    }
    if let Some(member) = text(&["member"]) {
        arguments["member"] = json!(member);
    }
    Ok(arguments)
}

/// A turn's reply as its session's events arrive, each taken once: chunks
/// appended and a snapshot replacing what came before, as the reply is read
/// whole from the journal.
#[derive(Default)]
pub(super) struct Reply {
    pub(super) text: String,
    /// Counts the changes to `text`, so an unchanged reply is not read again.
    pub(super) revision: u64,
    /// The last sequence number taken: the journal's and a listener's copy
    /// of one event are the same event.
    seen: u64,
}

impl Reply {
    /// Take one of the session's events; how `turn` ended, when this is its
    /// end.
    pub(super) fn take(&mut self, event: &SessionEvent, turn: &TurnId) -> Option<TurnStatus> {
        if event.seq <= self.seen {
            return None;
        }
        self.seen = event.seq;
        if event.turn_id.as_ref() != Some(turn) {
            return None;
        }
        match &event.event {
            SessionEventKind::AgentMessageChunk { text } => {
                if self.text.len() + text.len() <= MAX_REPLY_BYTES {
                    self.text.push_str(text);
                    self.revision += 1;
                }
            }
            SessionEventKind::AgentMessageSnapshot { text } => {
                if text.len() <= MAX_REPLY_BYTES {
                    self.text.clone_from(text);
                    self.revision += 1;
                }
            }
            SessionEventKind::TurnCompleted { status, .. } => return Some(status.clone()),
            _ => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use synchord_protocol::SessionId;

    fn complete(reply: &str, ended: bool) -> Vec<Value> {
        entries(reply, ended)
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    }

    /// While the lead writes its block, each entry counts once it is whole;
    /// the one still being written waits, and nothing earlier moves.
    #[test]
    fn entries_count_as_they_are_written() {
        let head = "Splitting the work.\n\n```hydra\n[{\"member\": \"codex-1\", \"title\": \"Parser\", \"brief\": \"Fix {the} [parser], \\\"now\\\".\"},\n {\"member\": \"codex-2\", \"brief\": \"Wr";
        assert_eq!(
            complete(head, false),
            [
                json!({"action": "start", "agent": "", "member": "codex-1", "title": "Parser", "brief": "Fix {the} [parser], \"now\"."})
            ]
        );
        let whole = format!("{head}ite the docs.\"}}]\n```\nThat is all.");
        let found = complete(&whole, false);
        assert_eq!(found.len(), 2);
        assert_eq!(found[1]["brief"], "Write the docs.");
        assert_eq!(complete(&whole, true), found);
        // A whole object in a line not yet ended counts too.
        assert_eq!(
            complete(
                "```hydra\n{\"agent\": \"Muse Code\", \"brief\": \"Look.\"}",
                false
            ),
            [json!({"action": "start", "agent": "muse", "brief": "Look."})]
        );
        // The opening line still being written is no block yet.
        assert!(entries("Now:\n```hyd", false).is_empty());
        assert!(entries("```hydra\n", false).is_empty());
    }

    #[test]
    fn a_reply_names_its_entries_in_hydra_blocks_only() {
        let reply = "```rust\nfn main() { [1, 2] }\n```\n```hydra\n[{\"agent\": \"codex\", \"task\": \"Parser\", \"prompt\": \"Fix it.\"}]\n```\n```\n```hydra inside a plain block\n```";
        assert_eq!(
            complete(reply, true),
            [json!({"action": "start", "agent": "codex", "title": "Parser", "brief": "Fix it."})]
        );
    }

    /// What cannot start is said once the reply shows it: a block that holds
    /// no entries, an entry that is no object or no JSON, and, once the reply
    /// ended, one it cut off. Whole entries around them still start.
    #[test]
    fn what_cannot_start_is_said_where_it_is() {
        let reasons = |reply: &str, ended: bool| {
            entries(reply, ended)
                .into_iter()
                .map(|entry| entry.err())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            reasons("```hydra\nnot json\n```", true),
            [Some(NOT_A_BLOCK.to_owned())]
        );
        // Known as soon as it begins.
        assert_eq!(
            reasons("```hydra\nnot", false),
            [Some(NOT_A_BLOCK.to_owned())]
        );
        assert_eq!(
            reasons("```hydra\n```", true),
            [Some(NOT_A_BLOCK.to_owned())]
        );
        assert_eq!(
            reasons(
                "```hydra\n[{\"brief\": \"a\"}, \"text\", {\"brief\": x}, {\"brief\": \"b\"},]\n```",
                true
            ),
            [
                None,
                Some(NOT_AN_OBJECT.to_owned()),
                Some(NOT_JSON.to_owned()),
                None
            ]
        );
        let open = "```hydra\n[{\"brief\": \"a\"}, {\"brief\": \"b";
        assert_eq!(reasons(open, false), [None]);
        assert_eq!(reasons(open, true), [None, Some(CUT_OFF.to_owned())]);
        // An array the reply leaves open after whole entries lost nothing.
        assert_eq!(reasons("```hydra\n[{\"brief\": \"a\"}", true), [None]);
    }

    /// A turn's reply is read from its events, each once, whichever way it
    /// arrived; other turns' events are not its.
    #[test]
    fn a_reply_takes_each_of_its_turns_events_once() {
        let session = SessionId::new();
        let (turn, other) = (TurnId::new(), TurnId::new());
        let event = |seq: u64, turn: &TurnId, event: SessionEventKind| SessionEvent {
            session_id: session.clone(),
            seq,
            turn_id: Some(turn.clone()),
            event,
        };
        let chunk = |text: &str| SessionEventKind::AgentMessageChunk { text: text.into() };
        let mut reply = Reply::default();
        assert_eq!(reply.take(&event(1, &turn, chunk("Draft ")), &turn), None);
        assert_eq!(reply.take(&event(1, &turn, chunk("Draft ")), &turn), None);
        reply.take(&event(2, &other, chunk("Not mine. ")), &turn);
        reply.take(
            &event(
                3,
                &turn,
                SessionEventKind::AgentMessageSnapshot {
                    text: "Changed ".into(),
                },
            ),
            &turn,
        );
        reply.take(&event(4, &turn, chunk("parse.rs.")), &turn);
        assert_eq!(reply.text, "Changed parse.rs.");
        assert_eq!(
            reply.take(
                &event(
                    5,
                    &turn,
                    SessionEventKind::TurnCompleted {
                        status: TurnStatus::Completed,
                        stop_reason: "end_turn".into()
                    }
                ),
                &turn
            ),
            Some(TurnStatus::Completed)
        );
    }
}
