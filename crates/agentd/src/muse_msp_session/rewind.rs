//! Muse Code's own way back to before one of the person's messages, its
//! terminal's `/rewind`: "Creates a new conversation branch. Your files stay
//! unchanged." The host names the messages the loaded session can go back to
//! (`session/rewindPoints`), and `session/rewind` publishes a child session
//! that ends before one of them. The session it came from stays as it is,
//! and any host can resume the child. These are experimental methods,
//! measured on 1.4.25 with the echo provider.
//!
//! A message sent in this native session goes by its turn's id. A child --
//! a rewind's or a fork's -- names the messages it was given anew and keeps
//! their order, so those are told apart by their words, all of them in turn
//! or none: the wrong message is never gone back to.
//!
//! The output of a `!` command goes to the model with the message after it
//! and stays, but no child takes it along, a whole fork included (asked of
//! muse-spark-1.2 on 1.4.25): the model no longer knows what it printed,
//! which the conversation then says.
use std::time::Instant;

use super::*;
use crate::session::ForkTurn;

/// The most one page gives, and the most pages read.
const PAGE: u32 = 200;
const MAX_PAGES: usize = 50;
/// Reading a long record takes Muse Code a while (16 s for one of 100 MB).
const READ_WAIT: Duration = Duration::from_secs(60);
const PUBLISH_WAIT: Duration = Duration::from_secs(60);

const NOT_A_MESSAGE: &str = "This turn was a command, not a message Muse Code was sent, so its conversation holds nothing to go back to before.";
const BEGUN_BY_MUSE: &str =
    "Muse Code began this turn itself. Go back to before one of your messages.";
const UNKNOWN: &str = "Muse Code's conversation does not show for sure which of its messages this is, so nothing was rewound.";
const GOAL: &str = "Muse Code cannot go back in a conversation that has had a goal. Fork it from an earlier message instead.";
const OUTPUT_LEFT: &str = "Going back, Muse Code did not take along what the ! commands above printed: its model no longer sees their output.";
const KEPT_LATER: &str =
    "This conversation began before Muse Code kept the points it goes back to.";
const MOVED_ON: &str = "Muse Code's conversation has moved on since; try again.";
const UNCONFIRMED: &str =
    "Muse Code did not confirm in time that it went back. The conversation continues where it was.";

/// A message the session can go back to before.
#[derive(Clone, Debug, PartialEq)]
struct Point {
    id: String,
    /// The words it was shown as (`displayText`, which is the recorded prompt).
    words: String,
    /// What `session/rewind` takes for it; opaque.
    selection: String,
    /// `exact`, or that Muse Code cannot, or not without a loss.
    capability: String,
    reasons: Vec<String>,
}

fn point(candidate: &Value) -> Option<Point> {
    let text = |name: &str| candidate.get(name)?.as_str().map(str::to_owned);
    Some(Point {
        id: text("unitId")?,
        words: text("displayText")?,
        selection: text("selection")?,
        capability: text("capability")?,
        reasons: candidate
            .get("losses")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|loss| loss.get("reason")?.as_str().map(str::to_owned))
            .collect(),
    })
}

/// Why a point cannot be gone back to exactly.
fn blocked(point: &Point) -> String {
    if point.reasons.iter().any(|why| why == "goalHistoryPresent") {
        return GOAL.to_owned();
    }
    let why = if point.reasons.is_empty() {
        point.capability.clone()
    } else {
        point.reasons.join(", ")
    };
    format!("Muse Code cannot go back to before this message: {why}")
}

/// Whether a `!` command is among the turns a rewind keeps, with its output
/// still in the session it leaves: one an earlier rewind kept is gone.
pub(crate) fn kept_a_command(
    events: &[synchord_protocol::SessionEvent],
    kept: &[&ForkTurn],
) -> bool {
    use synchord_protocol::SessionEventKind::ConversationRewound;
    let since = events
        .iter()
        .rposition(|event| matches!(event.event, ConversationRewound { .. }))
        .map_or(0, |last| last + 1);
    kept.iter().filter(|turn| ran_a_command(turn)).any(|turn| {
        events[since..]
            .iter()
            .any(|event| event.turn_id.as_ref() == Some(&turn.id))
    })
}

/// A `!` command's turn, which Muse Code runs outside its conversation's
/// messages.
fn ran_a_command(turn: &ForkTurn) -> bool {
    crate::session::user_shell_command(&turn.prompt).is_some()
}

/// Whether the turn is in Muse Code's conversation.
fn in_muse(turn: &ForkTurn) -> bool {
    !turn.answered_by_synchord() && !ran_a_command(turn)
}

/// A turn that began with a message sent to Muse Code, which is what it
/// can go back to before.
fn sent(turn: &ForkTurn) -> bool {
    in_muse(turn) && !turn.prompt.is_empty()
}

/// The point of `turns[at]`'s message. Both lists are oldest first.
fn point_of<'a>(points: &'a [Point], turns: &[&ForkTurn], at: usize) -> Option<&'a Point> {
    let target = &turns[at].id;
    let of = |turn: &ForkTurn| points.iter().find(|point| point.id == turn.id.as_str());
    if let Some(point) = of(turns[at]) {
        return Some(point);
    }
    // What the session was given comes before anything sent in it.
    let given: Vec<&Point> = points
        .iter()
        .take_while(|point| !turns.iter().any(|turn| turn.id.as_str() == point.id))
        .collect();
    let sent_here = turns
        .iter()
        .position(|turn| of(turn).is_some())
        .unwrap_or(turns.len());
    let copied: Vec<&&ForkTurn> = turns[..sent_here]
        .iter()
        .filter(|turn| sent(turn))
        .collect();
    let same = given.len() == copied.len()
        && given
            .iter()
            .zip(&copied)
            .all(|(point, turn)| point.words == turn.prompt);
    let place = copied.iter().position(|turn| &turn.id == target)?;
    same.then(|| given[place])
}

impl MuseMspSession {
    /// Whether this host goes back at all: only one that serves the whole
    /// family answers this read, with what it can do for the session.
    pub(super) async fn host_rewinds(&self) -> bool {
        let read = self.msp.call(
            "session/rewindRead",
            json!({"sessionId": self.msp_session_id.as_ref()}),
        );
        matches!(
            timeout(Duration::from_secs(10), read).await,
            Ok(Ok(answer)) if answer.pointer("/rewindAvailability/state").is_some_and(Value::is_string)
        )
    }

    /// Every message the session can go back to before, oldest first, and
    /// the loaded instance of the session they belong to.
    async fn rewind_points(&self) -> Result<(String, Vec<Point>), String> {
        let mut newest_first = Vec::new();
        let mut instance: Option<String> = None;
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let mut params = json!({"sessionId": self.msp_session_id.as_ref(), "limit": PAGE});
            if let Some(cursor) = &cursor {
                params["cursor"] = json!(cursor);
            }
            let page = timeout(READ_WAIT, self.msp.call("session/rewindPoints", params))
                .await
                .map_err(|_| "Muse Code did not list in time what it can go back to.".to_owned())?
                .map_err(|error| {
                    format!("Muse Code did not list what it can go back to: {error}")
                })?;
            let of = page
                .get("sourceInstanceId")
                .and_then(Value::as_str)
                .ok_or(UNKNOWN)?;
            if instance.as_deref().is_some_and(|known| known != of) {
                return Err(MOVED_ON.to_owned());
            }
            instance = Some(of.to_owned());
            if page.get("emptyReason").and_then(Value::as_str) == Some("inputsPredateRewindSupport")
            {
                return Err(KEPT_LATER.to_owned());
            }
            // One that cannot be read would put every later one out of place.
            for candidate in page
                .get("candidates")
                .and_then(Value::as_array)
                .ok_or(UNKNOWN)?
            {
                newest_first.push(point(candidate).ok_or(UNKNOWN)?);
            }
            cursor = page
                .get("nextCursor")
                .and_then(Value::as_str)
                .map(str::to_owned);
            if cursor.is_none() {
                newest_first.reverse();
                return Ok((instance.unwrap_or_default(), newest_first));
            }
        }
        Err(UNKNOWN.to_owned())
    }

    /// Have Muse Code publish the branch that ends before `turns[at]`'s
    /// message, and give its id; `turns` are the conversation's, oldest
    /// first. This session is left as it is.
    pub(crate) async fn branch_before(
        &self,
        turns: &[&ForkTurn],
        at: usize,
    ) -> Result<String, String> {
        let turn = turns[at];
        if !in_muse(turn) {
            return Err(NOT_A_MESSAGE.to_owned());
        }
        if !sent(turn) {
            return Err(BEGUN_BY_MUSE.to_owned());
        }
        let (instance, points) = self.rewind_points().await?;
        let point = point_of(&points, turns, at).ok_or(UNKNOWN)?;
        if point.capability != "exact" {
            return Err(blocked(point));
        }
        let (attempt, branch) = (command_id(), command_id());
        let admitted = self.msp.call(
            "session/rewind",
            json!({
                "sessionId": self.msp_session_id.as_ref(),
                "sourceInstanceId": instance,
                "commandId": attempt,
                "childSessionId": branch,
                "publicationCommandId": command_id(),
                "selection": point.selection,
                "backgroundTasks": "keep",
            }),
        );
        match timeout(READ_WAIT, admitted).await {
            Ok(Ok(_)) => {}
            Ok(Err(error)) => return Err(format!("Muse Code did not go back: {error}")),
            Err(_) => return Err(UNCONFIRMED.to_owned()),
        }
        self.published(&attempt, &branch).await?;
        Ok(branch)
    }

    /// The taking of a rewind is not its end: the branch is there once
    /// Muse Code says it is published.
    async fn published(&self, attempt: &str, branch: &str) -> Result<(), String> {
        let until = Instant::now() + PUBLISH_WAIT;
        while Instant::now() < until {
            let read = self.msp.call(
                "session/rewindRead",
                json!({"sessionId": self.msp_session_id.as_ref(), "attemptId": attempt}),
            );
            let seen = timeout(READ_WAIT, read)
                .await
                .map_err(|_| UNCONFIRMED.to_owned())?
                .map_err(|error| format!("Muse Code did not go back: {error}"))?;
            let text = |name: &str| {
                seen.pointer(&format!("/attempt/{name}"))
                    .and_then(Value::as_str)
            };
            if text("childSessionId") == Some(branch) {
                let state = text("publicationState");
                if state == Some("published") {
                    return Ok(());
                }
                if state == Some("rejected") || text("phase") == Some("failed") {
                    let why = text("error/message").unwrap_or("it gave no reason");
                    return Err(format!("Muse Code did not go back: {why}"));
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err(UNCONFIRMED.to_owned())
    }

    /// The branch that ends with the last of `turns`: cut before the next
    /// message after it, which keeps a turn that was stopped or failed.
    /// `None` where nothing was sent after it.
    pub(super) async fn branch_through(
        &self,
        turns: &[ForkTurn],
        later: &[ForkTurn],
    ) -> Option<Result<String, String>> {
        let next = later.iter().position(sent)?;
        let all: Vec<&ForkTurn> = turns.iter().chain(later).collect();
        Some(self.branch_before(&all, turns.len() + next).await)
    }

    /// The conversation is on the branch: its record keeps the turns and
    /// marks them rewound. `commands`: a `!` command is among those kept.
    pub(crate) async fn record_rewind(&self, to_before: &TurnId, commands: bool) {
        self.emit(
            None,
            synchord_protocol::SessionEventKind::ConversationRewound {
                to_before: to_before.clone(),
            },
        )
        .await;
        // Of the conversation, not of a turn: it stands above the box
        // until the next message.
        if commands {
            self.emit(
                None,
                synchord_protocol::SessionEventKind::Notice {
                    level: synchord_protocol::NoticeLevel::Warning,
                    text: OUTPUT_LEFT.to_owned(),
                },
            )
            .await;
        }
    }

    /// The name the person gave this session in Muse Code, which a branch
    /// does not take with it.
    pub(crate) async fn given_name(&self) -> Option<String> {
        let read = self.msp.call(
            "session/read",
            json!({"sessionId": self.msp_session_id.as_ref(), "excludeItems": true}),
        );
        let answer = timeout(Duration::from_secs(5), read).await.ok()?.ok()?;
        let session = answer.get("session")?;
        (session.get("nameOrigin")?.as_str()? == "custom")
            .then(|| session.get("name")?.as_str().map(str::to_owned))
            .flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(id: &str, prompt: &str, stop_reason: &str) -> ForkTurn {
        ForkTurn {
            id: TurnId::parse(id).unwrap(),
            prompt: prompt.to_owned(),
            skill: None,
            stop_reason: Some(stop_reason.to_owned()),
            background: false,
        }
    }

    fn given(id: &str, words: &str) -> Point {
        Point {
            id: id.to_owned(),
            words: words.to_owned(),
            selection: format!("selection-{id}"),
            capability: "exact".to_owned(),
            reasons: Vec::new(),
        }
    }

    fn found<'a>(points: &'a [Point], turns: &[ForkTurn], at: usize) -> Option<&'a str> {
        let turns: Vec<&ForkTurn> = turns.iter().collect();
        point_of(points, &turns, at).map(|point| point.id.as_str())
    }

    #[test]
    fn a_message_sent_in_this_session_goes_by_its_turn() {
        let turns = [
            turn("turn-1", "go on", "completed"),
            turn("turn-2", "go on", "cancelled"),
            turn("turn-3", "third", "completed"),
        ];
        // Whatever its words: Muse Code may show them another way.
        let points = [
            given("turn-1", "other words"),
            given("turn-2", "go on"),
            given("turn-3", "third"),
        ];
        assert_eq!(found(&points, &turns, 0), Some("turn-1"));
        assert_eq!(found(&points, &turns, 1), Some("turn-2"));
    }

    #[test]
    fn what_a_branch_was_given_is_told_by_every_message_in_turn() {
        let turns = [
            turn("turn-1", "go on", "completed"),
            turn("turn-2", "/usage", "client_command"),
            turn("turn-3", "!ls", "user_shell"),
            turn("turn-4", "go on", "completed"),
            turn("turn-5", "sent here", "completed"),
        ];
        // As 1.4.25 lists them: given anew, in order, the last its own.
        let points = [
            given("343ad98f", "go on"),
            given("3dab90be", "go on"),
            given("turn-5", "sent here"),
        ];
        assert_eq!(found(&points, &turns, 0), Some("343ad98f"));
        assert_eq!(found(&points, &turns, 3), Some("3dab90be"));
        assert_eq!(found(&points, &turns, 4), Some("turn-5"));
        // Commands are not messages of Muse Code's.
        assert_eq!(found(&points, &turns, 1), None);
        assert_eq!(found(&points, &turns, 2), None);
        // Nothing was sent in the branch yet.
        assert_eq!(found(&points[..2], &turns[..4], 3), Some("3dab90be"));
    }

    #[test]
    fn a_message_not_known_for_sure_is_no_point() {
        let turns = [
            turn("turn-1", "one", "completed"),
            turn("turn-2", "two", "completed"),
            turn("turn-3", "here", "completed"),
        ];
        // One too many, one too few, and other words: none of them is told.
        for points in [
            vec![
                given("a", "one"),
                given("b", "two"),
                given("c", "two"),
                given("turn-3", "here"),
            ],
            vec![given("a", "two"), given("turn-3", "here")],
            vec![
                given("a", "one"),
                given("b", "changed"),
                given("turn-3", "here"),
            ],
        ] {
            assert_eq!(found(&points, &turns, 0), None, "{points:?}");
            assert_eq!(found(&points, &turns, 1), None, "{points:?}");
            assert_eq!(found(&points, &turns, 2), Some("turn-3"), "{points:?}");
        }
    }

    #[test]
    fn a_point_says_why_it_is_held_back() {
        let candidate = json!({"capability": "blocked", "displayText": "b A", "unitId": "turn-1", "selection": "rs1.x",
            "losses": [{"count": 1, "reason": "goalHistoryPresent"}]});
        let read = point(&candidate).unwrap();
        assert_eq!(
            (read.words.as_str(), read.selection.as_str()),
            ("b A", "rs1.x")
        );
        assert_eq!(blocked(&read), GOAL);
        let other = Point {
            reasons: vec!["beforeRetainedFloor".into()],
            ..read
        };
        assert!(blocked(&other).ends_with(": beforeRetainedFloor"));
        let unsure = Point {
            capability: "reviewRequired".into(),
            reasons: Vec::new(),
            ..other
        };
        assert!(blocked(&unsure).ends_with(": reviewRequired"));
        assert_eq!(point(&json!({"unitId": "turn-1"})), None);
    }
}
