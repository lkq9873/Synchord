//! Literal occurrences over retained, authoritative conversation text. Native
//! ids and processes are unnecessary; all five Agents share this journal.
use crate::event_journal::{EventJournal, EventJournalError, PassiveHistory};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use synchord_protocol::{
    ConversationMatchRange, ConversationOccurrence, ConversationSpeaker, ReadSearchWindowParams,
    ReadSearchWindowResponse, SearchConversationParams, SearchConversationResponse, SessionEvent,
    SessionEventKind, SessionId, TurnId,
};

const MAX_QUERY_BYTES: usize = 1024;
const MAX_QUERY_CHARS: usize = 256;
const MAX_TOKEN: usize = 32768;
const MAX_TURNS: usize = 100_000;
const WINDOW_BYTES: usize = 3 * 1024 * 1024;
const CONTEXT_BYTES: usize = 512 * 1024;

fn invalid(message: &str) -> EventJournalError {
    EventJournalError::Search(message.into())
}
fn encode(value: &impl Serialize) -> String {
    URL_SAFE_NO_PAD.encode(serde_json::to_vec(value).expect("search token serialization"))
}
fn decode<T: serde::de::DeserializeOwned>(token: &str) -> Result<T, EventJournalError> {
    if token.len() > MAX_TOKEN {
        return Err(invalid("Search token exceeds its limit"));
    }
    let bytes = URL_SAFE_NO_PAD
        .decode(token)
        .map_err(|_| invalid("Invalid search token"))?;
    serde_json::from_slice(&bytes).map_err(|_| invalid("Invalid search token"))
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Cursor {
    version: u8,
    session_id: SessionId,
    revision: String,
    query: String,
    case_sensitive: bool,
    seq: u64,
    event_end: u32,
    through: u64,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Anchor {
    version: u8,
    session_id: SessionId,
    revision: String,
    seq: u64,
    event_end: u32,
    turn_id: Option<TurnId>,
    turn_start: Option<u64>,
    matched_seqs: Vec<u64>,
    through: u64,
}

#[derive(Default)]
struct Metadata {
    latest: HashMap<Option<TurnId>, u64>,
    last_text: HashMap<Option<TurnId>, u64>,
    starts: HashMap<TurnId, u64>,
    retracted: HashSet<TurnId>,
}
impl Metadata {
    fn read(source: &PassiveHistory<'_>, through: u64) -> Result<Self, EventJournalError> {
        let mut value = Self::default();
        let mut too_many = false;
        let mut oversized_id = false;
        source.visit(1, through, |e| {
            if e.turn_id
                .as_ref()
                .is_some_and(|id| id.as_str().len() > 1024)
            {
                oversized_id = true;
                return false;
            }
            match &e.event {
                SessionEventKind::TurnStarted { .. } => {
                    if let Some(t) = &e.turn_id {
                        value.starts.entry(t.clone()).or_insert(e.seq);
                    }
                }
                SessionEventKind::TurnRetracted { .. } => {
                    if let Some(t) = &e.turn_id {
                        value.retracted.insert(t.clone());
                    }
                }
                SessionEventKind::AgentMessageSnapshot { .. } => {
                    value.latest.insert(e.turn_id.clone(), e.seq);
                    value.last_text.insert(e.turn_id.clone(), e.seq);
                }
                SessionEventKind::AgentMessageChunk { .. } => {
                    value.last_text.insert(e.turn_id.clone(), e.seq);
                }
                _ => {}
            }
            too_many = value.starts.len() > MAX_TURNS
                || value.last_text.len() > MAX_TURNS
                || value.retracted.len() > MAX_TURNS;
            !too_many
        })?;
        if oversized_id {
            return Err(EventJournalError::Capacity(
                "stored turn identity exceeds the search limit".into(),
            ));
        }
        if too_many {
            return Err(invalid(
                "Conversation search exceeds 100,000 retained turns",
            ));
        }
        Ok(value)
    }
}

struct Needle {
    chars: Vec<char>,
    prefix: Vec<usize>,
    sensitive: bool,
}
impl Needle {
    fn new(query: &str, sensitive: bool) -> Self {
        let chars: Vec<char> = if sensitive {
            query.chars().collect()
        } else {
            query.chars().flat_map(char::to_lowercase).collect()
        };
        let mut prefix = vec![0; chars.len()];
        for i in 1..chars.len() {
            let mut j = prefix[i - 1];
            while j > 0 && chars[i] != chars[j] {
                j = prefix[j - 1];
            }
            if chars[i] == chars[j] {
                j += 1;
            }
            prefix[i] = j;
        }
        Self {
            chars,
            prefix,
            sensitive,
        }
    }
}

#[derive(Clone)]
struct Unit {
    ch: char,
    seq: u64,
    offset: u32,
    global: u64,
}
#[derive(Default)]
struct Matcher {
    matched: usize,
    history: VecDeque<Unit>,
    global: u64,
    last_end: u64,
}
struct Hit {
    snippet: String,
    offset: u32,
    length: u32,
    ranges: Vec<ConversationMatchRange>,
    event_end: u32,
}
impl Matcher {
    /// KMP plus a bounded original-character ring: streamed splits and Unicode
    /// lowercase expansion retain source UTF-16 coordinates without joining a
    /// whole answer (or retaining its old chunks).
    fn push(
        &mut self,
        needle: &Needle,
        seq: u64,
        text: &str,
        mut found: impl FnMut(Hit) -> bool,
    ) -> bool {
        let mut local = 0u32;
        let mut chars = text.chars();
        while let Some(ch) = chars.next() {
            let width = ch.len_utf16() as u32;
            // Keep per-character folding on the stack even for very long answers.
            let original = std::iter::once(ch).take(usize::from(needle.sensitive));
            let folded = ch.to_lowercase().filter(|_| !needle.sensitive);
            for folded in original.chain(folded) {
                self.history.push_back(Unit {
                    ch,
                    seq,
                    offset: local,
                    global: self.global,
                });
                while self.history.len() > needle.chars.len() + 96 {
                    self.history.pop_front();
                }
                while self.matched > 0 && folded != needle.chars[self.matched] {
                    self.matched = needle.prefix[self.matched - 1];
                }
                if folded == needle.chars[self.matched] {
                    self.matched += 1;
                }
                if self.matched == needle.chars.len() {
                    self.matched = 0; // Non-overlapping occurrences, like the interface's literal find.
                    let start = self.history.len() - needle.chars.len();
                    if self.history[start].global < self.last_end {
                        continue;
                    }
                    let matched_global = self.history[start].global;
                    let mut unique = Vec::new();
                    for u in &self.history {
                        if unique.last().is_none_or(|p: &&Unit| p.global != u.global) {
                            unique.push(u);
                        }
                    }
                    let match_at = unique
                        .iter()
                        .position(|u| u.global == matched_global)
                        .expect("retained match start");
                    let from = match_at.saturating_sub(32);
                    let mut snippet = String::new();
                    if unique[from].global > 0 {
                        snippet.push('…');
                    }
                    for u in &unique[from..match_at] {
                        snippet.push(u.ch);
                    }
                    let offset = snippet.encode_utf16().count() as u32;
                    let mut ranges: Vec<ConversationMatchRange> = Vec::new();
                    for u in &unique[match_at..] {
                        snippet.push(u.ch);
                        if let Some(last) = ranges.last_mut()
                            && last.seq == u.seq
                            && last.offset + last.length == u.offset
                        {
                            last.length += u.ch.len_utf16() as u32;
                        } else {
                            ranges.push(ConversationMatchRange {
                                seq: u.seq,
                                offset: u.offset,
                                length: u.ch.len_utf16() as u32,
                            });
                        }
                    }
                    let length = snippet.encode_utf16().count() as u32 - offset;
                    let mut rest = chars.clone();
                    for next in rest.by_ref().take(56) {
                        snippet.push(next);
                    }
                    if rest.next().is_some() {
                        snippet.push('…');
                    }
                    self.last_end = self.global + u64::from(width);
                    if !found(Hit {
                        snippet,
                        offset,
                        length,
                        ranges,
                        event_end: local + width,
                    }) {
                        return false;
                    }
                }
            }
            local += width;
            self.global += u64::from(width);
        }
        true
    }
}

pub(crate) fn search(
    root: &Path,
    params: &SearchConversationParams,
) -> Result<SearchConversationResponse, EventJournalError> {
    let query = params.query.trim();
    if query.is_empty() || query.len() > MAX_QUERY_BYTES || query.chars().count() > MAX_QUERY_CHARS
    {
        return Err(invalid(
            "Search requires 1–256 characters and at most 1,024 UTF-8 bytes",
        ));
    }
    let limit = params.limit.unwrap_or(20) as usize;
    if limit == 0 || limit > 100 {
        return Err(invalid("Search limit must be between 1 and 100"));
    }
    let needle = Needle::new(query, params.case_sensitive);
    let normalized: String = needle.chars.iter().collect();
    EventJournal::with_passive_history(root, &params.session_id, |source| {
        let cursor = params.cursor.as_deref().map(decode::<Cursor>).transpose()?;
        if let Some(c) = &cursor {
            if c.version != 1
                || c.session_id != params.session_id
                || c.query != normalized
                || c.case_sensitive != params.case_sensitive
            {
                return Err(invalid(
                    "Search cursor belongs to another conversation or query",
                ));
            }
            if !source.keeps_revision(c.through, &c.revision)? {
                return Err(invalid("Conversation changed; restart search"));
            }
        }
        let through = cursor.as_ref().map_or(source.last_seq, |c| c.through);
        let revision = cursor
            .as_ref()
            .map_or_else(|| source.revision.clone(), |c| c.revision.clone());
        let meta = Metadata::read(source, through)?;
        let mut streams: HashMap<Option<TurnId>, Matcher> = HashMap::new();
        let mut occurrences = Vec::new();
        let mut positions = Vec::new();
        let mut response_bytes = 0usize;
        let mut has_more = false;
        let mut previous_seq = 0u64;
        source.visit(1, through, |e| {
            if previous_seq.checked_add(1) != Some(e.seq) {
                streams.clear();
            }
            previous_seq = e.seq;
            if e.turn_id
                .as_ref()
                .is_some_and(|t| meta.retracted.contains(t))
            {
                return true;
            }
            let (speaker, text, assistant) = match &e.event {
                SessionEventKind::TurnStarted {
                    prompt,
                    origin: None,
                    ..
                } => {
                    let words = prompt
                        .rsplit_once("\n\n---\nSynchord team: ")
                        .map_or(prompt.as_str(), |(words, _)| words);
                    (ConversationSpeaker::You, words, false)
                }
                SessionEventKind::TurnSteered { prompt, .. } => {
                    (ConversationSpeaker::You, prompt.as_str(), false)
                }
                SessionEventKind::AgentMessageChunk { text }
                | SessionEventKind::AgentMessageSnapshot { text }
                    if e.seq >= *meta.latest.get(&e.turn_id).unwrap_or(&0) =>
                {
                    (ConversationSpeaker::Agent, text.as_str(), true)
                }
                _ => return true,
            };
            let mut single = Matcher::default();
            let matcher = if assistant {
                streams.entry(e.turn_id.clone()).or_default()
            } else {
                &mut single
            };
            let keep_going = matcher.push(&needle, e.seq, text, |hit| {
                if cursor
                    .as_ref()
                    .is_some_and(|c| (e.seq, hit.event_end) <= (c.seq, c.event_end))
                {
                    return true;
                }
                let anchor = Anchor {
                    version: 1,
                    session_id: params.session_id.clone(),
                    revision: revision.clone(),
                    through,
                    seq: e.seq,
                    matched_seqs: hit.ranges.iter().map(|r| r.seq).collect(),
                    event_end: hit.event_end,
                    turn_id: e.turn_id.clone(),
                    turn_start: e.turn_id.as_ref().and_then(|t| meta.starts.get(t)).copied(),
                };
                let occurrence = ConversationOccurrence {
                    id: encode(&anchor),
                    turn_id: e.turn_id.clone(),
                    speaker,
                    seq: e.seq,
                    snippet: hit.snippet,
                    offset: hit.offset,
                    length: hit.length,
                    ranges: hit.ranges,
                };
                let size = serde_json::to_vec(&occurrence)
                    .expect("serializable occurrence")
                    .len();
                if occurrences.len() == limit || response_bytes + size > WINDOW_BYTES {
                    has_more = true;
                    return false;
                }
                response_bytes += size;
                positions.push((e.seq, hit.event_end));
                occurrences.push(occurrence);
                true
            });
            if assistant && meta.last_text.get(&e.turn_id) == Some(&e.seq) {
                streams.remove(&e.turn_id);
            }
            keep_going
        })?;
        let next_cursor = if has_more {
            let (seq, event_end) = *positions
                .last()
                .expect("one bounded occurrence fits the page");
            Some(encode(&Cursor {
                version: 1,
                session_id: params.session_id.clone(),
                revision: revision.clone(),
                through,
                query: normalized,
                case_sensitive: params.case_sensitive,
                seq,
                event_end,
            }))
        } else {
            None
        };
        Ok(SearchConversationResponse {
            occurrences,
            next_cursor,
            revision,
            searched_through_seq: through,
            compacted_prefix_omitted: source.compacted_prefix_omitted,
        })
    })
}

fn text_event(event: &SessionEvent) -> bool {
    matches!(
        event.event,
        SessionEventKind::TurnStarted { .. }
            | SessionEventKind::TurnSteered { .. }
            | SessionEventKind::AgentMessageChunk { .. }
            | SessionEventKind::AgentMessageSnapshot { .. }
    )
}

pub(crate) fn window(
    root: &Path,
    params: &ReadSearchWindowParams,
) -> Result<ReadSearchWindowResponse, EventJournalError> {
    let anchor: Anchor = decode(&params.occurrence_id)?;
    if anchor.version != 1
        || anchor.session_id != params.session_id
        || anchor.seq == 0
        || anchor.seq > anchor.through
        || anchor.matched_seqs.is_empty()
        || anchor.matched_seqs.len() > 768
        || anchor.matched_seqs.last() != Some(&anchor.seq)
        || anchor
            .matched_seqs
            .windows(2)
            .any(|pair| pair[0] >= pair[1])
    {
        return Err(invalid(
            "Invalid occurrence or another conversation's occurrence",
        ));
    }
    let before = u64::from(params.before_events.unwrap_or(24));
    let after = u64::from(params.after_events.unwrap_or(24));
    if before > 128 || after > 128 {
        return Err(invalid(
            "Search window context must be at most 128 events on each side",
        ));
    }
    EventJournal::with_passive_history(root, &params.session_id, |source| {
        if !source.keeps_revision(anchor.through, &anchor.revision)? {
            return Err(invalid("Conversation changed; restart search"));
        }
        let mut extra = anchor.matched_seqs.clone();
        extra.extend(anchor.turn_start);
        extra.sort_unstable();
        extra.dedup();
        let first_context = anchor.seq.saturating_sub(before);
        let last_context = anchor.seq.saturating_add(after).min(anchor.through);
        let mut matched = Vec::new();
        let mut context: Vec<(SessionEvent, usize)> = Vec::new();
        let mut matched_bytes = 0usize;
        let mut context_bytes = 0usize;
        let mut turn_start = None;
        let mut invalid_target = false;
        let mut oversized = false;
        source.visit_with_matches(first_context, last_context, &extra, |e| {
            let size = serde_json::to_vec(e).map_or(usize::MAX, |b| b.len());
            if anchor.matched_seqs.binary_search(&e.seq).is_ok() {
                if e.turn_id != anchor.turn_id || !text_event(e) {
                    invalid_target = true;
                    return false;
                }
                matched_bytes = matched_bytes.saturating_add(size);
                if matched_bytes > WINDOW_BYTES - CONTEXT_BYTES {
                    oversized = true;
                    return false;
                }
                matched.push(e.clone());
            } else if e.seq >= first_context && e.seq <= last_context && size <= CONTEXT_BYTES {
                context_bytes += size;
                context.push((e.clone(), size));
                while context_bytes > CONTEXT_BYTES {
                    let at = context
                        .iter()
                        .enumerate()
                        .max_by_key(|(_, (e, _))| e.seq.abs_diff(anchor.seq))
                        .expect("context is not empty")
                        .0;
                    context_bytes -= context.swap_remove(at).1;
                }
            }
            if Some(e.seq) == anchor.turn_start
                && e.turn_id == anchor.turn_id
                && matches!(e.event, SessionEventKind::TurnStarted { .. })
                && size <= 256 * 1024
            {
                turn_start = Some(e.clone());
            }
            true
        })?;
        if oversized {
            return Err(EventJournalError::Capacity(
                "matching text exceeds the bounded search window".into(),
            ));
        }
        if invalid_target || matched.len() != anchor.matched_seqs.len() {
            return Err(invalid(
                "Matching event is no longer available; restart search",
            ));
        }
        matched.extend(context.into_iter().map(|(e, _)| e));
        matched.sort_by_key(|e| e.seq);
        if turn_start
            .as_ref()
            .is_some_and(|start| matched.iter().any(|e| e.seq == start.seq))
        {
            turn_start = None;
        }
        let first = matched.first().expect("matching text is present").seq;
        let last = matched.last().expect("matching text is present").seq;
        Ok(ReadSearchWindowResponse {
            events: matched,
            turn_start,
            target_seq: anchor.seq,
            window_after_seq: first.saturating_sub(1),
            next_after_seq: last,
            has_more_before: first > source.first_seq,
            has_more_after: last < anchor.through,
            compacted_prefix_omitted: source.compacted_prefix_omitted,
            revision: anchor.revision,
            searched_through_seq: anchor.through,
        })
    })
}

enum Query {
    Search(SearchConversationParams),
    Window(ReadSearchWindowParams),
}
impl Query {
    fn session(&self) -> &SessionId {
        match self {
            Self::Search(p) => &p.session_id,
            Self::Window(p) => &p.session_id,
        }
    }
}

/// Bound expensive blocking work before taking the history lock. Dropping a
/// disconnected RPC cannot release its permit while the worker still runs.
pub(crate) async fn request(
    client: &synchord_protocol::RpcClient,
    state: &std::sync::Arc<crate::ServerState>,
    request: synchord_protocol::RpcRequest,
) -> crate::RequestOutcome {
    static WORKERS: std::sync::LazyLock<std::sync::Arc<tokio::sync::Semaphore>> =
        std::sync::LazyLock::new(|| std::sync::Arc::new(tokio::sync::Semaphore::new(2)));
    let query = if request.method == "session.searchOccurrences" {
        serde_json::from_value(request.params).map(Query::Search)
    } else {
        serde_json::from_value(request.params).map(Query::Window)
    };
    let query = match query {
        Ok(q) => q,
        Err(e) => {
            client
                .respond_error(request.id, -32602, format!("invalid params: {e}"))
                .await?;
            return Ok(true);
        }
    };
    let root = {
        let store = state.durable_store.lock().await;
        store
            .contains_session(query.session())
            .then(|| store.root().to_path_buf())
    };
    let Some(root) = root else {
        client
            .respond_error(request.id, -32004, "durable session not found")
            .await?;
        return Ok(true);
    };
    let permit = match WORKERS.clone().try_acquire_owned() {
        Ok(p) => p,
        Err(_) => {
            client
                .respond_error(
                    request.id,
                    -32025,
                    "Conversation search is busy; retry shortly",
                )
                .await?;
            return Ok(true);
        }
    };
    let result = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        match query {
            Query::Search(p) => search(&root, &p)
                .and_then(|r| serde_json::to_value(r).map_err(|e| invalid(&e.to_string()))),
            Query::Window(p) => window(&root, &p)
                .and_then(|r| serde_json::to_value(r).map_err(|e| invalid(&e.to_string()))),
        }
    })
    .await;
    match result {
        Ok(Ok(value)) => client.respond_success(request.id, value).await?,
        Ok(Err(EventJournalError::Search(message))) => {
            let code = if message == "Conversation changed; restart search" {
                -32024
            } else {
                -32602
            };
            client.respond_error(request.id, code, message).await?;
        }
        Ok(Err(error)) => {
            client
                .respond_error(request.id, -32021, error.to_string())
                .await?
        }
        Err(_) => {
            client
                .respond_error(request.id, -32603, "Conversation search worker failed")
                .await?
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests;
