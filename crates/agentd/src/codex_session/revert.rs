//! Taking a Codex conversation back to before a message, in place:
//! `thread/revert {threadId, beforeTurnId}` replaces the thread's durable
//! history with the turns before that one, and answers the thread with
//! `thread/reverted` after (0.160.0 schema: "This only changes persisted
//! conversation history. It does not revert local file changes."). Measured
//! with a loopback model (a local measurement): after
//! reverting before the second of three turns, the next request held the
//! first message and the new one only.
//!
//! Synchord names each of its turns to Codex as the user message's
//! `clientId` (`clientUserMessageId`); a turn Codex began itself has Codex's
//! turn id as its Synchord id. A `!` command's turn is one Codex begins for
//! `thread/shellCommand` and holds no user message, only the command's
//! `commandExecution` item of source `userShell`; the record keeps that
//! item's id as its tool call's. Codex 0.171.0 lists the item under its turn
//! by the same id while the thread runs, after a restart and in a fork
//! (measured 2026-11-23 with a loopback model, `codex app-server` driven
//! directly). A turn Synchord answered itself, or one that never reached
//! Codex, has none of these and leaves nothing in Codex's thread.

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};
use synchord_protocol::{RewindConversationResponse, SessionEvent, SessionEventKind, TurnId};

use super::{CodexSession, FORK_TURN_PAGES};
use crate::session::{ForkTurn, user_shell_command};

/// Codex's turns of this thread, oldest first, and where the Codex turn of a
/// Synchord turn is among them.
pub(super) struct NativeTurns {
    listed: Vec<Listed>,
    by_client: HashMap<String, usize>,
    by_id: HashMap<String, usize>,
    by_shell_item: HashMap<String, usize>,
    /// Every turn of the thread was listed, the oldest included.
    complete: bool,
}

/// One of Codex's turns, as `thread/turns/list` shows it.
struct Listed {
    id: String,
    /// It holds a person's message no client named.
    unnamed: bool,
    /// It holds a `!` command's `userShell` item.
    shell: bool,
}

/// One listed turn and what names it: its messages' `clientId`s, its
/// `userShell` items' ids.
type ListedTurn = (Listed, Vec<String>, Vec<String>);

/// The `userShell` items the record holds for each `!` command's turn.
#[derive(Default)]
pub(super) struct RecordedItems(HashMap<TurnId, Vec<String>>);

impl RecordedItems {
    pub(super) fn of(events: &[SessionEvent]) -> Self {
        let mut shells: HashSet<&TurnId> = HashSet::new();
        let mut items: HashMap<TurnId, Vec<String>> = HashMap::new();
        for event in events {
            let Some(turn) = event.turn_id.as_ref() else {
                continue;
            };
            match &event.event {
                SessionEventKind::TurnStarted { prompt, origin, .. }
                    if origin.is_none() && user_shell_command(prompt).is_some() =>
                {
                    shells.insert(turn);
                }
                SessionEventKind::ToolCall { tool_call_id, .. } if shells.contains(turn) => {
                    let ids = items.entry(turn.clone()).or_default();
                    if !ids.iter().any(|id| id == tool_call_id.as_str()) {
                        ids.push(tool_call_id.as_str().to_owned());
                    }
                }
                _ => {}
            }
        }
        Self(items)
    }

    fn of_turn(&self, turn: &TurnId) -> &[String] {
        self.0.get(turn).map_or(&[], Vec::as_slice)
    }
}

/// A turn of `thread/turns/list`'s `data`, if it names itself.
fn listed(turn: &Value) -> Option<ListedTurn> {
    let id = turn.get("id").and_then(Value::as_str)?.to_owned();
    let mut clients = Vec::new();
    let mut shell_items = Vec::new();
    let mut unnamed = false;
    for item in turn
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        match item.get("type").and_then(Value::as_str) {
            Some("userMessage") => match item.get("clientId").and_then(Value::as_str) {
                Some(client) => clients.push(client.to_owned()),
                None => unnamed = true,
            },
            Some("commandExecution")
                if item.get("source").and_then(Value::as_str) == Some("userShell") =>
            {
                if let Some(item) = item.get("id").and_then(Value::as_str) {
                    shell_items.push(item.to_owned());
                }
            }
            _ => {}
        }
    }
    let shell = !shell_items.is_empty();
    Some((Listed { id, unnamed, shell }, clients, shell_items))
}

impl NativeTurns {
    /// From the listing's turns as Codex gives them, newest first.
    fn new(newest_first: Vec<ListedTurn>, complete: bool) -> Self {
        let mut native = Self {
            listed: Vec::with_capacity(newest_first.len()),
            by_client: HashMap::new(),
            by_id: HashMap::new(),
            by_shell_item: HashMap::new(),
            complete,
        };
        for (at, (turn, clients, shell_items)) in newest_first.into_iter().rev().enumerate() {
            native.by_id.insert(turn.id.clone(), at);
            for client in clients {
                native.by_client.insert(client, at);
            }
            for item in shell_items {
                native.by_shell_item.insert(item, at);
            }
            native.listed.push(turn);
        }
        native
    }

    /// Where the Codex turn of a Synchord turn is, if Synchord finds one.
    fn position(&self, turn: &ForkTurn, recorded: &RecordedItems) -> Option<usize> {
        self.by_client
            .get(turn.id.as_str())
            .or_else(|| self.by_id.get(turn.id.as_str()))
            .or_else(|| {
                recorded
                    .of_turn(&turn.id)
                    .iter()
                    .find_map(|item| self.by_shell_item.get(item))
            })
            .copied()
    }

    /// The Codex turn of a Synchord turn, if Codex holds one.
    pub(super) fn of(&self, turn: &ForkTurn, recorded: &RecordedItems) -> Option<String> {
        self.position(turn, recorded)
            .map(|at| self.listed[at].id.clone())
    }
}

/// Why a turn of Codex's that no turn of the record accounts for keeps a
/// rewind from going ahead: it lies where the rewind would cut, so keeping
/// it and taking it out would each be a guess.
fn unaccounted(turn: &Listed) -> String {
    let what = if turn.unnamed {
        "a message Synchord did not name (sent before Synchord named its turns to Codex, or from another Codex client)"
    } else if turn.shell {
        "a shell command's turn the record does not match"
    } else {
        "a turn of Codex's own the record does not match (such as a compaction or a review)"
    };
    format!("Codex's thread holds {what} where this rewind would cut, so it was not rewound.")
}

/// The Codex turn to revert before, to take `held[from]` and everything after
/// it out of Codex's thread: its own, when Synchord finds it. Otherwise the
/// first later turn Synchord finds, provided nothing Codex holds between the
/// turns kept and that one is unaccounted for -- a turn Synchord answered
/// itself, or one that never reached Codex, leaves nothing there. `None` when
/// Codex holds nothing from there on.
fn revert_before(
    native: &NativeTurns,
    recorded: &RecordedItems,
    held: &[ForkTurn],
    from: usize,
) -> Result<Option<String>, String> {
    let (kept, taken) = held.split_at(from.min(held.len()));
    let chosen = taken.first().ok_or("No message to rewind to.")?;
    if let Some(own) = native.position(chosen, recorded) {
        return Ok(Some(native.listed[own].id.clone()));
    }
    let last_kept = kept
        .iter()
        .rev()
        .find_map(|turn| native.position(turn, recorded));
    if last_kept.is_none() && !native.complete {
        return Err("Codex's thread is longer than Synchord reads, and that message is not among the turns it read, so it was not rewound.".to_owned());
    }
    let first_taken = taken
        .iter()
        .find_map(|turn| native.position(turn, recorded));
    if let (Some(kept), Some(taken)) = (last_kept, first_taken)
        && taken <= kept
    {
        return Err(
            "Codex's thread does not hold this conversation's turns in its order, so it was not rewound."
                .to_owned(),
        );
    }
    let accounted: HashSet<usize> = held
        .iter()
        .filter_map(|turn| native.position(turn, recorded))
        .collect();
    let start = last_kept.map_or(0, |at| at + 1);
    let end = first_taken.unwrap_or(native.listed.len());
    if let Some(stray) = (start..end).find(|at| !accounted.contains(at)) {
        return Err(unaccounted(&native.listed[stray]));
    }
    Ok(first_taken.map(|at| native.listed[at].id.clone()))
}

impl CodexSession {
    /// Codex's turns of this thread, read a page at a time.
    pub(super) async fn native_turns(&self) -> Result<NativeTurns, String> {
        let mut newest_first = Vec::new();
        let mut complete = false;
        let mut cursor: Option<String> = None;
        for _ in 0..FORK_TURN_PAGES {
            let mut params = json!({"threadId": self.native_thread_id.as_ref(), "itemsView": "full", "limit": 50});
            if let Some(cursor) = &cursor {
                params["cursor"] = json!(cursor);
            }
            let page = self
                .rpc
                .call("thread/turns/list", params)
                .await
                .map_err(|error| format!("Codex could not list this thread's turns: {error}"))?;
            newest_first.extend(
                page.get("data")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(listed),
            );
            cursor = page
                .get("nextCursor")
                .and_then(Value::as_str)
                .map(str::to_owned);
            if cursor.is_none() {
                complete = true;
                break;
            }
        }
        Ok(NativeTurns::new(newest_first, complete))
    }

    /// The `userShell` items this conversation's record holds; none for a
    /// conversation that keeps no record.
    pub(super) async fn recorded_items(&self) -> RecordedItems {
        let session = self.snapshot.lock().await.session_id.clone();
        self.event_journal
            .recorded(&session)
            .map(|events| RecordedItems::of(&events))
            .unwrap_or_default()
    }

    /// `turn_id`'s message and everything after it taken out of Codex's
    /// thread; the record keeps the turns and marks them rewound, and the
    /// message comes back for the composer.
    pub(crate) async fn rewind_conversation(
        &self,
        turn_id: &TurnId,
    ) -> Result<RewindConversationResponse, String> {
        if self.current_turn.lock().await.is_some() {
            return Err("Wait for the turn to end before rewinding.".to_owned());
        }
        let session = self.snapshot.lock().await.session_id.clone();
        let events = self
            .event_journal
            .recorded(&session)
            .ok_or("This conversation keeps no record to rewind.")?;
        let prompt = events
            .iter()
            .find_map(|event| match &event.event {
                SessionEventKind::TurnStarted { prompt, .. }
                    if event.turn_id.as_ref() == Some(turn_id) =>
                {
                    Some(prompt.clone())
                }
                _ => None,
            })
            .ok_or("That message is not part of this conversation.")?;
        let held = crate::session::held_turns(&events);
        let from = held
            .iter()
            .position(|turn| &turn.id == turn_id)
            .ok_or("That message was taken out of the conversation by an earlier rewind.")?;
        let native = self.native_turns().await?;
        let recorded = RecordedItems::of(&events);
        if let Some(before) = revert_before(&native, &recorded, &held, from)? {
            self.rpc
                .call(
                    "thread/revert",
                    json!({"threadId": self.native_thread_id.as_ref(), "beforeTurnId": before}),
                )
                .await
                .map_err(|error| format!("Codex could not rewind this thread: {error}"))?;
        }
        self.emit(
            None,
            SessionEventKind::ConversationRewound {
                to_before: turn_id.clone(),
            },
        )
        .await;
        Ok(RewindConversationResponse {
            prefill: Some(prompt).filter(|prompt| !prompt.trim().is_empty()),
            restored_files: Vec::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use synchord_protocol::{SessionId, ToolCallId, ToolCallStatus};

    fn turn(prompt: &str, stop_reason: &str) -> ForkTurn {
        ForkTurn {
            id: TurnId::new(),
            prompt: prompt.to_owned(),
            skill: None,
            stop_reason: Some(stop_reason.to_owned()),
            background: false,
        }
    }

    /// A listed turn holding a user message named `client` (`None`: unnamed).
    fn message(id: &str, client: Option<&TurnId>) -> Value {
        json!({"id": id, "items": [{"type": "userMessage", "id": format!("u-{id}"),
            "clientId": client.map(TurnId::as_str)}]})
    }

    /// A listed turn Codex began for a `!` command, as 0.171.0 lists it.
    fn shell(id: &str, item: &str) -> Value {
        json!({"id": id, "items": [{"type": "commandExecution", "id": item, "source": "userShell",
            "command": "/bin/bash -lc 'echo hi'"}]})
    }

    fn native(oldest_first: &[Value], complete: bool) -> NativeTurns {
        NativeTurns::new(
            oldest_first.iter().rev().filter_map(listed).collect(),
            complete,
        )
    }

    /// The record of `turns`, a `!` command's turns with their item.
    fn record(turns: &[(&ForkTurn, Option<&str>)]) -> RecordedItems {
        let session = SessionId::new();
        let mut events = Vec::new();
        for (turn, item) in turns {
            let mut push = |event| {
                events.push(SessionEvent {
                    session_id: session.clone(),
                    seq: events.len() as u64 + 1,
                    turn_id: Some(turn.id.clone()),
                    event,
                });
            };
            push(SessionEventKind::TurnStarted {
                prompt: turn.prompt.clone(),
                attachments: Vec::new(),
                mentions: Vec::new(),
                skill: None,
                origin: None,
            });
            if let Some(item) = item {
                push(SessionEventKind::tool_call(
                    ToolCallId::parse(*item).unwrap(),
                    "echo hi".to_owned(),
                    ToolCallStatus::Completed,
                ));
            }
        }
        RecordedItems::of(&events)
    }

    #[test]
    fn a_message_is_reverted_before_its_own_codex_turn() {
        let sent = turn("say one", "completed");
        let answered = turn("/status", "client_command");
        let later = turn("say two", "completed");
        let begun = ForkTurn {
            id: TurnId::parse("codex-turn-9").unwrap(),
            background: true,
            ..turn("", "completed")
        };
        let listing = native(
            &[
                message("codex-turn-1", Some(&sent.id)),
                message("codex-turn-2", Some(&later.id)),
                json!({"id": "codex-turn-9", "items": []}),
            ],
            true,
        );
        let held = [sent, answered, later, begun];
        let none = RecordedItems::default();
        assert_eq!(
            revert_before(&listing, &none, &held, 0),
            Ok(Some("codex-turn-1".to_owned()))
        );
        // A turn Synchord answered stands for the next one Codex holds.
        assert_eq!(
            revert_before(&listing, &none, &held, 1),
            Ok(Some("codex-turn-2".to_owned()))
        );
        // One Codex began is named by Codex's id.
        assert_eq!(
            revert_before(&listing, &none, &held, 3),
            Ok(Some("codex-turn-9".to_owned()))
        );
    }

    /// A `!` command's turn is Codex's own. Rewinding to
    /// a command Synchord answered before it takes it out of Codex too, and
    /// rewinding to it reverts before it, not "sent before Synchord named its
    /// turns".
    #[test]
    fn a_shell_commands_turn_is_found_by_its_item() {
        let first = turn("say one", "completed");
        let status = turn("/status", "client_command");
        let again = turn("!echo AGAINMARK", "completed");
        let listing = native(
            &[
                message("codex-turn-1", Some(&first.id)),
                shell("codex-shell", "item-again"),
            ],
            true,
        );
        let recorded = record(&[
            (&first, None),
            (&status, None),
            (&again, Some("item-again")),
        ]);
        let held = [first, status, again];
        assert_eq!(
            revert_before(&listing, &recorded, &held, 1),
            Ok(Some("codex-shell".to_owned()))
        );
        assert_eq!(
            revert_before(&listing, &recorded, &held, 2),
            Ok(Some("codex-shell".to_owned()))
        );
        // Without the item in the record, Codex's turn for it is unaccounted
        // for: refused, not recorded as done while Codex keeps it.
        let refused = revert_before(&listing, &RecordedItems::default(), &held, 1).unwrap_err();
        assert!(refused.contains("shell command's turn"), "{refused}");
        let refused = revert_before(&listing, &RecordedItems::default(), &held, 2).unwrap_err();
        assert!(refused.contains("shell command's turn"), "{refused}");
    }

    #[test]
    fn nothing_codex_holds_from_a_command_on_is_nothing_to_revert() {
        let first = turn("say one", "completed");
        let status = turn("/status", "client_command");
        // A local command that failed ends with its error, and a message
        // whose turn/start failed never reached Codex: neither left a turn.
        let usage = turn("/usage", "Codex could not read the account");
        let failed = turn("say two", "turn/start failed: closed");
        let listing = native(&[message("codex-turn-1", Some(&first.id))], true);
        let none = RecordedItems::default();
        let held = [first, status, usage, failed];
        assert_eq!(revert_before(&listing, &none, &held, 1), Ok(None));
        assert_eq!(revert_before(&listing, &none, &held, 2), Ok(None));
        assert_eq!(revert_before(&listing, &none, &held, 3), Ok(None));
    }

    /// With a later turn Codex holds that Synchord cannot
    /// place, reverting before the next one it finds would leave that turn in
    /// Codex while the record says it is gone.
    #[test]
    fn a_turn_codex_holds_where_the_rewind_cuts_refuses_it() {
        let first = turn("say one", "completed");
        let status = turn("/status", "client_command");
        let compact = turn("/compact", "compacted");
        let last = turn("say two", "completed");
        let listing = native(
            &[
                message("codex-turn-1", Some(&first.id)),
                json!({"id": "codex-compaction", "items": [{"type": "contextCompaction", "id": "c"}]}),
                message("codex-turn-3", Some(&last.id)),
            ],
            true,
        );
        let none = RecordedItems::default();
        let held = [first, status, compact, last];
        let refused = revert_before(&listing, &none, &held, 1).unwrap_err();
        assert!(refused.contains("compaction"), "{refused}");
        // From a message Codex holds, everything after it goes.
        assert_eq!(
            revert_before(&listing, &none, &held, 3),
            Ok(Some("codex-turn-3".to_owned()))
        );
    }

    /// "sent before Synchord named its turns to Codex" is said only when
    /// Codex holds a message no client named.
    #[test]
    fn only_an_unnamed_message_is_said_to_be_from_before_names() {
        let old = turn("an old message", "completed");
        let later = turn("say two", "completed");
        let none = RecordedItems::default();
        let held = [old, later];
        let with_unnamed = native(
            &[
                message("codex-turn-1", None),
                message("codex-turn-2", Some(&held[1].id)),
            ],
            true,
        );
        let refused = revert_before(&with_unnamed, &none, &held, 0).unwrap_err();
        assert!(refused.contains("sent before Synchord named"), "{refused}");
        // Codex holds no such message: it never reached Codex, and the
        // rewind takes the rest out.
        let without = native(&[message("codex-turn-2", Some(&held[1].id))], true);
        assert_eq!(
            revert_before(&without, &none, &held, 0),
            Ok(Some("codex-turn-2".to_owned()))
        );
        // A thread longer than Synchord reads might hold it among the turns
        // not read: refused.
        let partial = native(&[message("codex-turn-2", Some(&held[1].id))], false);
        assert!(revert_before(&partial, &none, &held, 0).is_err());
    }

    #[test]
    fn a_listed_turn_names_itself_by_message_and_shell_item() {
        let turn = listed(&json!({"id": "t", "items": [
            {"type": "userMessage", "id": "u1", "clientId": "c1"},
            {"type": "userMessage", "id": "u2", "clientId": null},
            {"type": "commandExecution", "id": "x1", "source": "userShell"},
            {"type": "commandExecution", "id": "x2", "source": "agent"},
        ]}))
        .unwrap();
        assert_eq!(turn.0.id, "t");
        assert!(turn.0.unnamed && turn.0.shell);
        assert_eq!(turn.1, ["c1"]);
        assert_eq!(turn.2, ["x1"]);
        assert!(listed(&json!({"items": []})).is_none());
    }
}
