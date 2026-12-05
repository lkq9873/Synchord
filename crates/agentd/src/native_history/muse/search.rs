//! Title and message-text search over Muse's own catalog. The vendor's
//! `session/list` text filter only matches name/title token prefixes
//! (measured on 1.4.4: `r4a0` finds its session, `4a0` finds
//! nothing, and message text is never matched), so a query is matched
//! here instead: case-insensitive literal text across the served name,
//! title and first prompt, then across each conversation's stored
//! `session.jsonl`, before pagination, in catalog order. Only the words
//! the person and the Agent wrote are matched: each line is parsed and
//! its message text taken, as Grok's `message_texts` does, so field
//! names and metadata never hit. Reads only: no host is started for
//! the match and no vendor file is written. A conversation whose
//! transcript is missing or unreadable matches on titles alone,
//! without a note. A transcript past the per-file cap is searched over
//! its newest bytes, like every other over-limit native read returning
//! the newest part.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::{Duration, Instant};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::muse_msp_history::MuseSessionMetadata;

pub(super) const PAGE: usize = 100;
const MAX_QUERY_BYTES: usize = 1024;
const MAX_MATCHES: usize = 10_000;
const CURSOR_PREFIX: &str = "muse:v1:";
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 32 * 1024 * 1024;
const SEARCH_SECONDS: u64 = 8;

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Cursor {
    offset: usize,
    query: String,
}

impl Cursor {
    pub(super) fn parse(cursor: Option<&str>, query: &str) -> Result<Self, String> {
        if query.len() > MAX_QUERY_BYTES || query.chars().any(char::is_control) {
            return Err("Invalid Muse Code history search (maximum 1024 bytes)".into());
        }
        let query = query.trim().to_lowercase();
        let Some(cursor) = cursor else {
            return Ok(Self { offset: 0, query });
        };
        let parsed: Self = cursor
            .strip_prefix(CURSOR_PREFIX)
            .and_then(|text| URL_SAFE_NO_PAD.decode(text).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .ok_or("Invalid Muse Code history cursor")?;
        if parsed.offset > MAX_MATCHES || parsed.query != query {
            return Err(
                "Muse Code history cursor does not match this search; refresh the catalog".into(),
            );
        }
        Ok(parsed)
    }

    fn encode(self) -> Result<String, String> {
        serde_json::to_vec(&self)
            .map(|bytes| format!("{CURSOR_PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes)))
            .map_err(|error| error.to_string())
    }
}

pub(super) struct Budget {
    max_file_bytes: u64,
    remaining_bytes: u64,
    deadline: Instant,
}

impl Budget {
    pub(super) fn standard() -> Self {
        Self {
            max_file_bytes: MAX_FILE_BYTES,
            remaining_bytes: MAX_TOTAL_BYTES,
            deadline: Instant::now() + Duration::from_secs(SEARCH_SECONDS),
        }
    }
}

fn title_hit(meta: &MuseSessionMetadata, query: &str) -> bool {
    [&meta.name, &meta.title, &meta.first_user_prompt]
        .into_iter()
        .flatten()
        .any(|field| field.to_lowercase().contains(query))
}

fn block_texts(blocks: Option<&Vec<Value>>, texts: &mut Vec<String>) {
    for block in blocks.into_iter().flatten() {
        let text_block = block
            .get("kind")
            .and_then(Value::as_str)
            .is_none_or(|kind| kind == "text");
        if text_block && let Some(text) = block.get("text").and_then(Value::as_str) {
            texts.push(text.to_owned());
        }
    }
}

/// User and Agent message bodies. Each line is parsed on its own, as
/// Grok's `message_texts` does, and only the words the person or the
/// Agent wrote are taken: a submitted prompt (journaled as the intake
/// command, the accepted intent and the run's start, any of which
/// carries it), its display form, a prompt steered into a running
/// turn, and a committed Agent message. Keys, reasoning, tool calls
/// and results, traces, background deliveries and retained frames are
/// never message text. A line the read cut is not valid JSON and is
/// skipped, at either end.
fn message_texts(bytes: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(bytes);
    let mut texts = Vec::new();
    for line in text.split('\n') {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(payload) = value.get("payload") else {
            continue;
        };
        match value.get("payload_type").and_then(Value::as_str) {
            Some("runtime.user_intent.accepted") => {
                for message in payload
                    .get("model_messages")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    block_texts(message.get("content").and_then(Value::as_array), &mut texts);
                }
                block_texts(
                    payload.get("refill_blocks").and_then(Value::as_array),
                    &mut texts,
                );
            }
            Some("runtime.command_intake.received") => {
                let command = payload.pointer("/record/command");
                if command.and_then(|command| command.get("kind").and_then(Value::as_str))
                    == Some("turn_queue_submit")
                    && let Some(prompt) = command
                        .and_then(|command| command.pointer("/payload/prompt"))
                        .and_then(Value::as_str)
                {
                    texts.push(prompt.to_owned());
                }
            }
            Some("runtime.session")
                if payload.get("kind").and_then(Value::as_str) == Some("run") =>
            {
                let event = payload.get("event");
                match event.and_then(|event| event.get("kind").and_then(Value::as_str)) {
                    Some("started" | "user_prompt_display") => {
                        if let Some(prompt) = event
                            .and_then(|event| event.get("prompt"))
                            .and_then(Value::as_str)
                        {
                            texts.push(prompt.to_owned());
                        }
                    }
                    Some("assistant_message_committed") => {
                        if let Some(text) = event
                            .and_then(|event| event.get("text"))
                            .and_then(Value::as_str)
                        {
                            texts.push(text.to_owned());
                        }
                    }
                    // A prompt typed while a run was active. Other queued
                    // deliveries are runtime noise, never the person's words.
                    Some("inbox_item_queued") => {
                        let steered = event
                            .and_then(|event| event.pointer("/source/source"))
                            .and_then(Value::as_str)
                            == Some("user_steer");
                        if steered {
                            let prompt = event
                                .and_then(|event| {
                                    event
                                        .pointer("/payload/prompt")
                                        .or_else(|| event.get("body"))
                                })
                                .and_then(Value::as_str);
                            if let Some(prompt) = prompt {
                                texts.push(prompt.to_owned());
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    texts
}

/// Whether the stored transcript holds the query, and whether the file
/// ran past the per-file cap. A file within the cap is read whole; a
/// longer one is searched over its newest capped bytes, since the log
/// is chronological and recent messages are what a search is for. A
/// match split by the cut is missed, as with any cap. A missing or
/// unreadable transcript simply cannot match on body.
fn body_hit(path: &Path, query: &str, max_file_bytes: u64) -> (bool, bool, u64) {
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(_) => return (false, false, 0),
    };
    let len = file.metadata().map(|meta| meta.len()).unwrap_or(u64::MAX);
    let truncated = len > max_file_bytes;
    if truncated && file.seek(SeekFrom::Start(len - max_file_bytes)).is_err() {
        return (false, false, 0);
    }
    let mut text = Vec::new();
    if file
        .take(max_file_bytes.saturating_add(1))
        .read_to_end(&mut text)
        .is_err()
    {
        return (false, false, 0);
    }
    // A file that grew between the metadata read and the read is still
    // only searched over the cap.
    let truncated = truncated || text.len() as u64 > max_file_bytes;
    text.truncate(max_file_bytes as usize);
    let hit = message_texts(&text)
        .iter()
        .any(|message| message.to_lowercase().contains(query));
    (hit, truncated, (text.len() as u64).min(max_file_bytes))
}

pub(super) struct Page {
    pub(super) matched: Vec<MuseSessionMetadata>,
    pub(super) next_cursor: Option<String>,
    pub(super) notes: Vec<String>,
}

/// Matches the catalog in order: a title hit costs no budget, otherwise
/// the stored transcript is read until the budget or the deadline runs
/// out, after which the rest match on titles alone. Returns the
/// cursor's page, its follower, and budget notes.
pub(super) fn run(
    sessions: &Path,
    catalog: &[MuseSessionMetadata],
    cursor: &Cursor,
    budget: &mut Budget,
) -> Result<Page, String> {
    let mut matched = Vec::new();
    let mut notes = Vec::new();
    let mut truncated_file = false;
    let mut bodies_open = true;
    for meta in catalog {
        if title_hit(meta, &cursor.query) {
            matched.push(meta.clone());
            continue;
        }
        if !bodies_open {
            continue;
        }
        if Instant::now() >= budget.deadline {
            notes.push(
                "Muse Code history search stopped reading message text after 8 seconds; later conversations matched on titles only."
                    .into(),
            );
            bodies_open = false;
            continue;
        }
        if budget.remaining_bytes == 0 {
            notes.push(
                "Muse Code history search stopped reading message text after its 32 MiB budget; later conversations matched on titles only."
                    .into(),
            );
            bodies_open = false;
            continue;
        }
        // A store the search cannot walk keeps its titles; failing the
        // whole search over one unreadable conversation would be worse.
        let transcript = super::removal::find_session_dir(sessions, &meta.session_id)
            .ok()
            .flatten()
            .map(|dir| dir.join("session.jsonl"));
        let Some(transcript) = transcript else {
            continue;
        };
        let (hit, truncated, read) = body_hit(&transcript, &cursor.query, budget.max_file_bytes);
        truncated_file |= truncated;
        budget.remaining_bytes = budget.remaining_bytes.saturating_sub(read);
        if hit {
            matched.push(meta.clone());
        }
    }
    if truncated_file {
        notes.push(
            "Muse Code history search reads only the newest 2 MiB of a conversation's message text; older parts were not searched."
                .into(),
        );
    }
    let start = cursor.offset.min(matched.len());
    let end = (start + PAGE).min(matched.len());
    let next = if end < matched.len() {
        Some(
            Cursor {
                offset: end,
                query: cursor.query.clone(),
            }
            .encode()?,
        )
    } else {
        None
    };
    Ok(Page {
        matched: matched[start..end].to_vec(),
        next_cursor: next,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(id: &str, name: Option<&str>) -> MuseSessionMetadata {
        MuseSessionMetadata {
            session_id: id.into(),
            status: "idle".into(),
            turn_count: 1,
            created_at: "2026-10-01T00:00:00Z".into(),
            updated_at: "2026-10-12T00:00:00Z".into(),
            path: "/tmp/native".into(),
            active_turn_id: None,
            forked_from: None,
            model_id: None,
            provider_id: None,
            workspace_root: None,
            title: None,
            name: name.map(str::to_owned),
            first_user_prompt: None,
            last_activity_at: None,
            branch: None,
            approval_mode: None,
            attention: None,
        }
    }

    fn store() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn transcript(root: &tempfile::TempDir, id: &str, body: &str) {
        let dir = root.path().join("2026/10/12").join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("session.jsonl"), body).unwrap();
    }

    fn budget() -> Budget {
        Budget {
            max_file_bytes: MAX_FILE_BYTES,
            remaining_bytes: MAX_TOTAL_BYTES,
            deadline: Instant::now() + Duration::from_secs(60),
        }
    }

    #[test]
    fn cursor_round_trip_binds_the_normalized_query() {
        let first = Cursor::parse(None, "  Garden ").unwrap();
        assert_eq!((first.offset, first.query.as_str()), (0, "garden"));
        let page = run(
            Path::new("/nonexistent"),
            &[meta("a", Some("garden"))],
            &first,
            &mut budget(),
        )
        .unwrap();
        assert_eq!(page.matched.len(), 1);
        assert!(page.next_cursor.is_none());
        // Another case of the same query still pages.
        let encoded = Cursor {
            offset: 1,
            query: "garden".into(),
        }
        .encode()
        .unwrap();
        let reparsed = Cursor::parse(Some(&encoded), "GARDEN").unwrap();
        assert_eq!(reparsed.offset, 1);
        let page = run(
            Path::new("/nonexistent"),
            &[meta("a", Some("garden"))],
            &reparsed,
            &mut budget(),
        )
        .unwrap();
        assert!(page.matched.is_empty());
        assert!(page.next_cursor.is_none());
    }

    #[test]
    fn cursor_rejects_another_query_and_foreign_cursors() {
        let encoded = Cursor {
            offset: 0,
            query: "garden".into(),
        }
        .encode()
        .unwrap();
        let wrong = Cursor::parse(Some(&encoded), "notes").unwrap_err();
        assert!(wrong.contains("does not match this search"), "{wrong}");
        let bogus = Cursor::parse(Some("bogus"), "garden").unwrap_err();
        assert_eq!(bogus, "Invalid Muse Code history cursor");
        let far = Cursor {
            offset: MAX_MATCHES + 1,
            query: "garden".into(),
        }
        .encode()
        .unwrap();
        assert!(Cursor::parse(Some(&far), "garden").is_err());
        let long = Cursor::parse(None, &"q".repeat(MAX_QUERY_BYTES + 1)).unwrap_err();
        assert!(long.contains("maximum 1024 bytes"), "{long}");
        assert!(Cursor::parse(None, "has\ncontrol").is_err());
    }

    #[test]
    fn titles_match_case_insensitively_across_all_three_fields() {
        let mut titled = meta("a", None);
        titled.title = Some("Checkout Counter".into());
        let mut prompted = meta("b", None);
        prompted.first_user_prompt = Some("番茄炒蛋".into());
        assert!(title_hit(&meta("c", Some("GARDEN notes")), "garden"));
        assert!(title_hit(&titled, "eck"));
        assert!(title_hit(&prompted, "番茄"));
        assert!(!title_hit(&meta("d", Some("garden")), "gardener"));
        assert!(!title_hit(&meta("e", None), "garden"));
    }

    #[test]
    fn message_texts_take_only_what_the_person_and_the_agent_wrote() {
        let lines = [
            // One submitted prompt, journaled three ways.
            r#"{"payload_type":"runtime.command_intake.received","payload":{"record":{"command":{"kind":"turn_queue_submit","payload":{"prompt":"Do the thing"}}}}}"#,
            r#"{"payload_type":"runtime.user_intent.accepted","payload":{"model_messages":[{"content":[{"kind":"text","text":"Do the thing"},{"kind":"image","text":"not-words"}]}],"refill_blocks":[{"kind":"text","text":"Do the thing"}]}}"#,
            r#"{"payload_type":"runtime.session","payload":{"kind":"run","event":{"kind":"started","prompt":"Do the thing"}}}"#,
            r#"{"payload_type":"runtime.session","payload":{"kind":"run","event":{"kind":"user_prompt_display","prompt":"Do the thing [Image 1]"}}}"#,
            r#"{"payload_type":"runtime.session","payload":{"kind":"run","event":{"kind":"assistant_message_committed","text":"Done did"}}}"#,
            r#"{"payload_type":"runtime.session","payload":{"kind":"run","event":{"kind":"inbox_item_queued","source":{"source":"user_steer"},"payload":{"prompt":"Also that"}}}}"#,
            // Noise: another intake kind, reasoning, a background
            // delivery, a retained frame, and plain garbage.
            r#"{"payload_type":"runtime.command_intake.received","payload":{"record":{"command":{"kind":"session_start","payload":{}}}}}"#,
            r#"{"payload_type":"runtime.session","payload":{"kind":"run","event":{"kind":"reasoning_committed","text":"hmm"}}}"#,
            r#"{"payload_type":"runtime.session","payload":{"kind":"run","event":{"kind":"inbox_item_queued","source":{"source":"background_task_terminal"},"body":"Background done"}}}"#,
            r#"{"retained_frame":"session_permission_transaction","children":[]}"#,
            "not json {",
        ];
        assert_eq!(
            message_texts(lines.join("\n").as_bytes()),
            [
                "Do the thing",
                "Do the thing",
                "Do the thing",
                "Do the thing",
                "Do the thing [Image 1]",
                "Done did",
                "Also that",
            ]
        );
    }

    #[test]
    fn bodies_match_in_order_and_cost_nothing_on_a_title_hit() {
        let root = store();
        let body = "{\"payload_type\":\"runtime.session\",\"payload\":{\"kind\":\"run\",\"event\":{\"kind\":\"assistant_message_committed\",\"text\":\"a GNOME sighting\"}}}\n";
        transcript(&root, "b", body);
        let catalog = [
            meta("a", Some("Gnome news")),
            meta("b", Some("Random")),
            meta("c", Some("Random")),
        ];
        let cursor = Cursor::parse(None, "gnome").unwrap();
        let mut limited = budget();
        limited.remaining_bytes = 1000;
        let page = run(root.path(), &catalog, &cursor, &mut limited).unwrap();
        assert_eq!(
            page.matched
                .iter()
                .map(|meta| meta.session_id.as_str())
                .collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert!(page.next_cursor.is_none());
        assert!(page.notes.is_empty());
        // Only the transcript read consumed budget: the title hit cost
        // nothing, and the missing transcript was skipped silently.
        assert_eq!(limited.remaining_bytes, 1000 - body.len() as u64);
    }

    #[test]
    fn a_transcript_past_the_cap_searches_its_newest_part_and_says_so() {
        let root = store();
        let near = "{\"payload_type\":\"runtime.session\",\"payload\":{\"kind\":\"run\",\"event\":{\"kind\":\"started\",\"prompt\":\"nearby\"}}}\n";
        let filler = "{\"payload_type\":\"runtime.session\",\"payload\":{\"kind\":\"run\",\"event\":{\"kind\":\"status\"}}}\n";
        let far = "{\"payload_type\":\"runtime.session\",\"payload\":{\"kind\":\"run\",\"event\":{\"kind\":\"assistant_message_committed\",\"text\":\"faraway\"}}}\n";
        transcript(&root, "a", &format!("{near}{filler}{filler}{far}"));
        let catalog = [meta("a", Some("Random"))];
        let mut capped = budget();
        capped.max_file_bytes = far.len() as u64;
        let cursor = Cursor::parse(None, "nearby").unwrap();
        let page = run(root.path(), &catalog, &cursor, &mut capped).unwrap();
        assert!(page.matched.is_empty());
        assert_eq!(page.notes.len(), 1);
        assert!(page.notes[0].contains("newest 2 MiB"), "{}", page.notes[0]);
        let cursor = Cursor::parse(None, "faraway").unwrap();
        let page = run(root.path(), &catalog, &cursor, &mut capped).unwrap();
        assert_eq!(page.matched.len(), 1);
        assert_eq!(page.notes.len(), 1);
        // A cut inside the newest line leaves nothing parseable there.
        capped.max_file_bytes = far.len() as u64 - 5;
        let cursor = Cursor::parse(None, "faraway").unwrap();
        let page = run(root.path(), &catalog, &cursor, &mut capped).unwrap();
        assert!(page.matched.is_empty());
    }

    #[test]
    fn an_exhausted_budget_or_deadline_leaves_titles_only_and_says_so() {
        let root = store();
        let body = "{\"payload_type\":\"runtime.session\",\"payload\":{\"kind\":\"run\",\"event\":{\"kind\":\"assistant_message_committed\",\"text\":\"hidden needle\"}}}\n";
        transcript(&root, "a", body);
        transcript(&root, "b", body);
        let catalog = [
            meta("a", Some("Random")),
            meta("b", Some("Random")),
            meta("c", Some("Needle titled")),
        ];
        let mut spent = budget();
        spent.remaining_bytes = 0;
        let cursor = Cursor::parse(None, "needle").unwrap();
        let page = run(root.path(), &catalog, &cursor, &mut spent).unwrap();
        assert_eq!(
            page.matched
                .iter()
                .map(|meta| meta.session_id.as_str())
                .collect::<Vec<_>>(),
            ["c"]
        );
        assert_eq!(page.notes.len(), 1);
        assert!(page.notes[0].contains("32 MiB budget"), "{}", page.notes[0]);
        let mut late = budget();
        late.deadline = Instant::now() - Duration::from_secs(1);
        let page = run(root.path(), &catalog, &cursor, &mut late).unwrap();
        assert_eq!(page.matched.len(), 1);
        assert_eq!(page.notes.len(), 1);
        assert!(page.notes[0].contains("8 seconds"), "{}", page.notes[0]);
    }
}
