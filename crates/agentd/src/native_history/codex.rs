//! App-server history; no thread is loaded by catalog or transcript reads.
use super::peer::HistoryReader;
use crate::shared_host::{Hold, SharedHost};
use serde_json::{Value, json};
use std::{collections::HashSet, sync::Arc, time::Duration};
use synchord_protocol::{
    AgentKind, AgentPath, ListNativeSessionsResponse, NativeSessionIdentity, NativeSessionSummary,
    ReadNativeSessionResponse, RpcClient, SessionEvent, SessionEventKind, SessionId,
    SessionTransport, TurnId, TurnStatus,
};

pub(super) async fn call(rpc: &RpcClient, method: &str, params: Value) -> Result<Value, String> {
    tokio::time::timeout(Duration::from_secs(15), rpc.call(method, params))
        .await
        .map_err(|_| format!("Codex {method} timed out"))?
        .map_err(|error| error.to_string())
}

/// Use the vendor's writer lock and deletion, never unlink its rollout here.
pub(super) async fn delete(identity: &NativeSessionIdentity) -> Result<(), String> {
    let peer = DeletePeer::open().await?;
    let result = delete_on(&peer, identity).await;
    peer.close().await;
    result
}

/// The app-server that may retain a closed conversation's writer. A hold keeps
/// it alive for deletion without subscribing to or resuming any thread. Native
/// thread/delete can release its own recorder; another process cannot do that.
pub(super) struct DeletePeer {
    hold: Arc<Hold>,
}

impl DeletePeer {
    pub(super) async fn open() -> Result<Self, String> {
        let hold = SharedHost::acquire(crate::codex_session::host_spec())
            .await
            .map_err(|error| error.to_string())?;
        hold.launched();
        Ok(Self { hold })
    }

    pub(super) async fn close(self) {
        self.hold.release().await;
    }
}

pub(super) async fn delete_on(
    peer: &DeletePeer,
    identity: &NativeSessionIdentity,
) -> Result<(), String> {
    // Sharing the native connection must not grant permission to stop a live
    // root or one of its subagents. The caller also guards opening sessions
    // and holds lifecycle through this operation.
    if peer.hold.host().holds_thread(&identity.native_session_id) {
        return Err("Close the Codex conversation owning this thread or subagent before deleting its native history".into());
    }
    peer.hold.host().root(&identity.native_session_id);
    call(
        &peer.hold.host().rpc,
        "thread/delete",
        json!({"threadId": identity.native_session_id}),
    )
    .await
    .map(|_| ())
    .map_err(|error| {
        if error.contains("active writer") {
            format!("Codex still has an active writer for this history. Close the native client holding this conversation and retry. Native reason: {error}")
        } else {
            error
        }
    })
}

/// Codex's desktop app, as its threads name it. Since its update of
/// 2026-11-20 it keeps a WSL project's conversations in that side's own
/// home, beside the CLI's: listed with them, and
/// continued here as they are, each says it is the app's.
const DESKTOP_ORIGINATOR: &str = "Codex Desktop";

fn summary(thread: &Value) -> Result<NativeSessionSummary, String> {
    let id = thread
        .get("id")
        .and_then(Value::as_str)
        .ok_or("Codex history omitted its thread ID")?;
    let identity = NativeSessionIdentity {
        agent: AgentKind::Codex,
        transport: SessionTransport::Native,
        native_session_id: id.into(),
    };
    super::validate_identity(&identity)?;
    let desktop = thread.get("originator").and_then(Value::as_str) == Some(DESKTOP_ORIGINATOR);
    Ok(NativeSessionSummary {
        identity,
        title: thread
            .get("name")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .or_else(|| {
                thread
                    .get("preview")
                    .and_then(Value::as_str)
                    .filter(|value| !value.is_empty())
            })
            .unwrap_or(id)
            .chars()
            .take(256)
            .collect(),
        workspace_path: thread
            .get("cwd")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(AgentPath::new)
            .transpose()
            .map_err(|error| error.to_string())?,
        updated_at: thread
            .get("updatedAt")
            .and_then(Value::as_u64)
            .map(|seconds| format!("Unix {seconds}")),
        model: thread
            .get("model")
            .and_then(Value::as_str)
            .map(str::to_owned),
        busy: thread.pointer("/status/type").and_then(Value::as_str) == Some("active"),
        imported_session_id: None,
        snippet: None,
        source_name: desktop.then(|| "Codex desktop".to_owned()),
        source_id: desktop.then(|| "app".to_owned()),
        source_workspace_path: None,
        archived: false,
        copy_to_continue_unavailable_reason: None,
        hidden_reason: None,
    })
}

/// Codex's threads, newest first; with `query`, those whose messages hold it
/// (`thread/search`, measured offline on 0.160.0: `{data: [{thread,
/// snippet}], nextCursor}`), each with the passage found.
pub(super) async fn list(
    cursor: Option<String>,
    query: Option<String>,
) -> Result<ListNativeSessionsResponse, String> {
    let query = query
        .map(|query| query.trim().to_owned())
        .filter(|query| !query.is_empty());
    let reader = HistoryReader::launch(AgentKind::Codex).await?;
    let sources = json!(["cli", "vscode", "appServer", "exec"]);
    let (method, mut params) = match &query {
        Some(term) => (
            "thread/search",
            json!({"searchTerm": term, "limit": 100, "sortKey": "updated_at", "sourceKinds": sources}),
        ),
        None => (
            "thread/list",
            json!({"limit": 100, "sortKey": "updated_at", "sourceKinds": sources, "useStateDbOnly": true}),
        ),
    };
    if let Some(cursor) = cursor {
        params["cursor"] = json!(cursor);
    }
    let result = call(&reader.rpc, method, params).await;
    reader.close().await;
    let result = result?;
    let data = result
        .get("data")
        .and_then(Value::as_array)
        .ok_or("Codex returned an invalid thread list")?;
    if data.len() > 200 {
        return Err("Codex returned an oversized thread list".into());
    }
    let cursor = next_cursor(&result)?;
    let sessions = if query.is_some() {
        data.iter()
            .map(|found| {
                let mut session = summary(found.get("thread").unwrap_or(&Value::Null))?;
                session.snippet = found
                    .get("snippet")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|snippet| !snippet.is_empty())
                    .map(|snippet| snippet.chars().take(300).collect());
                Ok(session)
            })
            .collect::<Result<_, String>>()?
    } else {
        data.iter().map(summary).collect::<Result<_, _>>()?
    };
    Ok(ListNativeSessionsResponse {
        notes: Vec::new(),
        sessions,
        next_cursor: cursor,
    })
}

fn next_cursor(result: &Value) -> Result<Option<String>, String> {
    match result.get("nextCursor") {
        Some(Value::Null) => Ok(None),
        Some(Value::String(cursor)) => {
            super::validate_opaque(cursor, "Codex history cursor", 4096)?;
            Ok(Some(cursor.clone()))
        }
        _ => Err("Codex history omitted its pagination cursor".into()),
    }
}

pub(super) async fn read(
    identity: &NativeSessionIdentity,
) -> Result<ReadNativeSessionResponse, String> {
    let reader = HistoryReader::launch(AgentKind::Codex).await?;
    let result = read_with(&reader.rpc, identity).await;
    reader.close().await;
    result
}

pub(super) async fn read_with(
    rpc: &RpcClient,
    identity: &NativeSessionIdentity,
) -> Result<ReadNativeSessionResponse, String> {
    let mut result = call(
        rpc,
        "thread/read",
        json!({"threadId":identity.native_session_id,"includeTurns":false}),
    )
    .await?;
    let thread = result
        .get("thread")
        .ok_or("Codex history omitted its thread")?;
    if summary(thread)?.identity != *identity {
        return Err("Codex history returned a different native thread".into());
    }
    let paginated = thread.get("historyMode").and_then(Value::as_str) == Some("paginated");
    let read_boundary = (
        thread.get("updatedAt").cloned(),
        thread.get("cwd").cloned(),
        thread.get("historyMode").cloned(),
    );
    let mut turns = Vec::new();
    let mut omitted = false;
    if paginated {
        let mut cursor = None;
        let mut seen = HashSet::new();
        let mut bytes = 0;
        for page_index in 0..40 {
            let mut params = json!({"threadId":identity.native_session_id,"limit":50,"sortDirection":"desc","itemsView":"full"});
            if let Some(cursor) = &cursor {
                params["cursor"] = json!(cursor);
            }
            let page = call(rpc, "thread/turns/list", params).await?;
            let data = page
                .get("data")
                .and_then(Value::as_array)
                .ok_or("Codex history omitted its turns")?;
            if data.len() > 100 {
                return Err("Codex returned an oversized turn page".into());
            }
            bytes += serde_json::to_vec(data)
                .map_err(|error| error.to_string())?
                .len();
            turns.extend(data.iter().cloned());
            cursor = next_cursor(&page)?;
            if bytes >= 4 * 1024 * 1024
                || turns.len() >= 2000
                || turns
                    .iter()
                    .map(|t| t["items"].as_array().map_or(0, Vec::len))
                    .sum::<usize>()
                    >= 4096
            {
                omitted = cursor.is_some();
                break;
            }
            if cursor.is_none() {
                break;
            }
            if data.is_empty() || !seen.insert(cursor.clone()) {
                return Err("Codex history pagination made no progress".into());
            }
            if page_index == 39 {
                omitted = true;
                break;
            }
        }
        turns.reverse();
        result = call(
            rpc,
            "thread/read",
            json!({"threadId":identity.native_session_id,"includeTurns":false}),
        )
        .await?;
        let latest = result
            .get("thread")
            .ok_or("Codex history omitted its thread")?;
        if read_boundary
            != (
                latest.get("updatedAt").cloned(),
                latest.get("cwd").cloned(),
                latest.get("historyMode").cloned(),
            )
        {
            return Err(
                "The native Codex history changed while being read; refresh before continuing"
                    .into(),
            );
        }
    } else {
        result = call(
            rpc,
            "thread/read",
            json!({"threadId":identity.native_session_id,"includeTurns":true}),
        )
        .await?;
        turns = result
            .pointer("/thread/turns")
            .and_then(Value::as_array)
            .ok_or("Codex history omitted its turn items")?
            .clone();
    }
    let session = summary(
        result
            .get("thread")
            .ok_or("Codex history omitted its thread")?,
    )?;
    if session.identity != *identity {
        return Err("Codex history returned a different native thread".into());
    }
    project(session, turns, omitted)
}

pub(super) fn project(
    mut session: NativeSessionSummary,
    turns: Vec<Value>,
    mut omitted: bool,
) -> Result<ReadNativeSessionResponse, String> {
    let (turns, cut) = bounded_turns(turns)?;
    omitted |= cut;
    let mut events = Vec::new();
    let mut seen_turns = HashSet::new();
    let mut notes = Vec::new();
    for turn in turns {
        if turn
            .get("itemsView")
            .and_then(Value::as_str)
            .is_some_and(|view| view != "full")
        {
            return Err("Codex returned abbreviated turn items instead of full history".into());
        }
        let id = turn
            .get("id")
            .and_then(Value::as_str)
            .ok_or("Codex history turn omitted its ID")?;
        if !seen_turns.insert(id.to_owned()) {
            return Err("Codex history returned a duplicate turn".into());
        }
        let turn_id = TurnId::parse(id).map_err(|error| error.to_string())?;
        let items = turn
            .get("items")
            .and_then(Value::as_array)
            .ok_or("Codex history turn omitted its items")?;
        let first_prompt = items.iter().position(|item| item["type"] == "userMessage");
        let mut emit = |event| {
            events.push(SessionEvent {
                session_id: SessionId::parse("native-history-preview").expect("static ID"),
                seq: events.len() as u64 + 1,
                turn_id: Some(turn_id.clone()),
                event,
            });
        };
        emit(SessionEventKind::TurnStarted {
            skill: None,
            prompt: first_prompt
                .map(|index| user_text(&items[index]))
                .unwrap_or_default(),
            attachments: Vec::new(),
            mentions: Vec::new(),
            origin: None,
        });
        for (index, item) in items.iter().enumerate() {
            match item
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
            {
                "userMessage" => {
                    if Some(index) != first_prompt {
                        emit(SessionEventKind::TurnSteered {
                            attachments: Vec::new(),
                            mentions: Vec::new(),
                            skill: None,
                            prompt: user_text(item),
                        });
                    }
                    if item
                        .get("content")
                        .and_then(Value::as_array)
                        .is_some_and(|parts| parts.iter().any(|part| part["type"] != "text"))
                    {
                        notes.push(
                            "Native attachment payloads are not included in this transcript."
                                .into(),
                        );
                    }
                }
                "agentMessage" | "plan" => emit(SessionEventKind::AgentMessageChunk {
                    text: format!(
                        "{}\n\n",
                        item.get("text").and_then(Value::as_str).unwrap_or_default()
                    ),
                }),
                // Each summary part a paragraph and each item ended by one, as
                // the live stream says them: items in a row must not run
                // together ("**A****B**").
                "reasoning" => emit(SessionEventKind::AgentThoughtChunk {
                    text: item
                        .get("summary")
                        .and_then(Value::as_array)
                        .map(|parts| {
                            parts
                                .iter()
                                .filter_map(Value::as_str)
                                .filter(|part| !part.trim().is_empty())
                                .map(|part| format!("{part}\n\n"))
                                .collect::<String>()
                        })
                        .unwrap_or_default(),
                }),
                kind => {
                    let terminal = item.get("status").and_then(Value::as_str) != Some("inProgress");
                    if let Some(event) = crate::codex_session::history_tool_event(item, terminal) {
                        emit(event);
                    } else {
                        emit(SessionEventKind::AgentMessageChunk {
                            text: format!(
                                "[{kind}] {}\n\n",
                                item.get("review")
                                    .or_else(|| item.get("text"))
                                    .and_then(Value::as_str)
                                    .unwrap_or_default()
                            ),
                        });
                    }
                }
            }
        }
        let status = match turn.get("status").and_then(Value::as_str) {
            Some("completed") => Some(TurnStatus::Completed),
            Some("failed") => Some(TurnStatus::Failed),
            Some("interrupted") => Some(TurnStatus::Cancelled),
            Some("inProgress") => {
                session.busy = true;
                None
            }
            _ => None,
        };
        if let Some(status) = status {
            emit(SessionEventKind::TurnCompleted {
                status,
                stop_reason: "Native history".into(),
            });
        }
    }
    if omitted {
        notes.push(super::EARLIER_OMITTED.into());
    }
    notes.sort();
    notes.dedup();
    Ok(ReadNativeSessionResponse {
        session,
        events,
        history_complete: !omitted,
        truncated: omitted,
        notes,
    })
}

/// Preserve the newest items, including a bounded tail of a single huge
/// output. The vendor keeps complete history; this is only its display.
fn bounded_turns(turns: Vec<Value>) -> Result<(Vec<Value>, bool), String> {
    fn clip(value: &mut Value) -> bool {
        match value {
            Value::String(text) if text.len() > 64 * 1024 => {
                let mut start = text.len() - 64 * 1024;
                while !text.is_char_boundary(start) {
                    start += 1;
                }
                *text = format!("[Earlier output omitted]\n{}", &text[start..]);
                true
            }
            Value::Array(values) => {
                let mut cut = false;
                for value in values {
                    cut |= clip(value);
                }
                cut
            }
            Value::Object(values) => {
                let mut cut = false;
                for value in values.values_mut() {
                    cut |= clip(value);
                }
                cut
            }
            _ => false,
        }
    }
    let mut retained = Vec::new();
    let mut bytes = 0;
    let mut count = 0;
    let mut cut = false;
    let mut full = false;
    for mut turn in turns.into_iter().rev() {
        if full || retained.len() >= 2000 {
            cut = true;
            break;
        }
        let items = turn
            .get_mut("items")
            .and_then(Value::as_array_mut)
            .ok_or("Codex history turn omitted its items")?;
        let old = std::mem::take(items);
        let nonempty = !old.is_empty();
        let mut kept = Vec::new();
        for mut item in old.into_iter().rev() {
            cut |= clip(&mut item);
            let mut size = serde_json::to_vec(&item).map_err(|e| e.to_string())?.len();
            if size > 4 * 1024 * 1024 {
                item = json!({"type":"agentMessage","id":item["id"],"text":"[Native item exceeds the display limit; its output is omitted.]"});
                size = 128;
                cut = true;
            }
            if count >= 4096 || bytes + size > 4 * 1024 * 1024 {
                cut = true;
                full = true;
                break;
            }
            count += 1;
            bytes += size;
            kept.push(item);
        }
        if nonempty && kept.is_empty() {
            break;
        }
        kept.reverse();
        *items = kept;
        retained.push(turn);
    }
    retained.reverse();
    Ok((retained, cut))
}

fn user_text(item: &Value) -> String {
    item.get("content")
        .and_then(Value::as_array)
        .map(|parts| {
            parts
                .iter()
                .filter(|part| part["type"] == "text")
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod source_tests {
    use super::*;

    /// Codex's desktop app keeps a WSL project's conversations in this
    /// side's own home since 2026-11-20: such a row says it is the app's,
    /// and is this store's to continue as it is.
    #[test]
    fn the_desktop_apps_threads_in_this_home_say_so() {
        let app = summary(&json!({"id":"t-1","name":"From the app","updatedAt":1,
            "originator":"Codex Desktop","source":"vscode"}))
        .unwrap();
        assert_eq!(app.source_id.as_deref(), Some("app"));
        assert_eq!(app.source_name.as_deref(), Some("Codex desktop"));
        assert_eq!(app.identity.native_session_id, "t-1");
        let cli = summary(&json!({"id":"t-2","originator":"codex_cli_rs","source":"cli"})).unwrap();
        assert_eq!((cli.source_id, cli.source_name), (None, None));
    }
}

#[cfg(test)]
mod reasoning_tests {
    use super::*;

    /// Codex models whose summaries are headings alone: two reasoning items
    /// in a row read as two paragraphs, never "**A****B**".
    #[test]
    fn reasoning_items_in_a_row_stay_apart() {
        let session =
            summary(&json!({"id":"original-native-id","name":"t","updatedAt":1790000000})).unwrap();
        let turns = vec![json!({"id":"turn-1","status":"completed","items":[
            {"type":"userMessage","id":"q","content":[{"type":"text","text":"q"}]},
            {"type":"reasoning","id":"r1","summary":["**Checking the build**"],"content":[]},
            {"type":"reasoning","id":"r2","summary":["**Reading the log**","Two parts."],"content":[]},
            {"type":"reasoning","id":"r3","summary":[],"content":[]},
        ]})];
        let read = project(session, turns, false).unwrap();
        let thought: String = read
            .events
            .iter()
            .filter_map(|event| match &event.event {
                SessionEventKind::AgentThoughtChunk { text } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            thought.trim(),
            "**Checking the build**\n\n**Reading the log**\n\nTwo parts."
        );
    }
}

#[cfg(test)]
mod tail_tests {
    use super::*;
    #[test]
    fn newest_items_survive_a_huge_turn_and_utf8_output() {
        let items = (0..5000)
            .map(|i| json!({"type":"agentMessage","id":i.to_string(),"text":format!("answer-{i}")}))
            .collect::<Vec<_>>();
        let (turns, cut) = bounded_turns(vec![json!({"id":"large-turn","items":items})]).unwrap();
        assert!(cut);
        assert_eq!(turns[0]["items"].as_array().unwrap().len(), 4096);
        assert_eq!(turns[0]["items"][0]["id"], "904");
        assert_eq!(turns[0]["items"][4095]["id"], "4999");
        let (turns,cut)=bounded_turns(vec![json!({"id":"large-output","items":[{"type":"agentMessage","text":format!("{}LATEST", "日".repeat(100000))}]})]).unwrap();
        assert!(cut);
        assert!(
            turns[0]["items"][0]["text"]
                .as_str()
                .unwrap()
                .ends_with("LATEST")
        );
    }
}
