mod removal;
pub(in crate::native_history) use removal::delete;
mod search;

use std::collections::HashSet;

use serde_json::Value;
use synchord_protocol::{
    AgentKind, AgentPath, ListNativeSessionsResponse, NativeSessionIdentity, NativeSessionSummary,
    ReadNativeSessionResponse, SessionTransport,
};

use super::{peer::HistoryReader, projection::MuseFold};
use crate::muse_msp_history::{
    self as msp, MuseSessionListParams, MuseSessionMetadata, MuseSessionReadParams,
    MuseViewPageParams, ViewPageDirection,
};

fn summary(session: MuseSessionMetadata) -> Result<NativeSessionSummary, String> {
    let identity = NativeSessionIdentity {
        agent: AgentKind::Muse,
        transport: SessionTransport::Msp,
        native_session_id: session.session_id,
    };
    super::validate_identity(&identity)?;
    let title = session
        .name
        .or(session.title)
        .or(session.first_user_prompt)
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| identity.native_session_id.clone());
    Ok(NativeSessionSummary {
        identity,
        title: title.chars().take(256).collect(),
        workspace_path: session
            .workspace_root
            .filter(|path| !path.is_empty())
            .map(AgentPath::new)
            .transpose()
            .map_err(|error| error.to_string())?,
        updated_at: Some(session.updated_at),
        model: session.model_id,
        busy: session.active_turn_id.is_some(),
        imported_session_id: None,
        snippet: None,
        source_name: None,
        source_id: None,
        source_workspace_path: None,
        archived: false,
        copy_to_continue_unavailable_reason: None,
        hidden_reason: None,
    })
}

pub(super) async fn list(
    cursor: Option<String>,
    query: Option<String>,
) -> Result<ListNativeSessionsResponse, String> {
    let query = query
        .map(|query| query.trim().to_owned())
        .filter(|query| !query.is_empty());
    let Some(query) = query else {
        return list_page(cursor).await;
    };
    let parsed = search::Cursor::parse(cursor.as_deref(), &query)?;
    let catalog = catalog_all().await?;
    let home =
        crate::muse_msp_subagents::muse_home().ok_or("Muse Code data home is unavailable.")?;
    let sessions = home.join("sessions");
    let page = tokio::task::spawn_blocking(move || {
        let mut budget = search::Budget::standard();
        search::run(&sessions, &catalog, &parsed, &mut budget)
    })
    .await
    .map_err(|error| error.to_string())??;
    Ok(ListNativeSessionsResponse {
        notes: page.notes,
        sessions: page
            .matched
            .into_iter()
            .map(summary)
            .collect::<Result<_, _>>()?,
        next_cursor: page.next_cursor,
    })
}

async fn list_page(cursor: Option<String>) -> Result<ListNativeSessionsResponse, String> {
    let reader = HistoryReader::launch(AgentKind::Muse).await?;
    let result = msp::list_sessions(
        &reader.rpc,
        &MuseSessionListParams {
            cursor,
            limit: Some(100),
            ..Default::default()
        },
    )
    .await;
    reader.close().await;
    let result = result.map_err(|error| error.to_string())?;
    if result.sessions.len() > 200 {
        return Err("Muse Code returned an oversized history page".into());
    }
    if let Some(cursor) = &result.next_cursor {
        super::validate_opaque(cursor, "history cursor", 4096)?;
    }
    Ok(ListNativeSessionsResponse {
        notes: Vec::new(),
        sessions: result
            .sessions
            .into_iter()
            .map(summary)
            .collect::<Result<_, _>>()?,
        next_cursor: result.next_cursor,
    })
}

const MAX_CATALOG_PAGES: usize = 100;
const MAX_CATALOG_SESSIONS: usize = 10_000;

/// The whole vendor catalog in order, for a search to filter before
/// pagination. Bounded like any other vendor page walk.
async fn catalog_all() -> Result<Vec<msp::MuseSessionMetadata>, String> {
    let reader = HistoryReader::launch(AgentKind::Muse).await?;
    let mut catalog = Vec::new();
    let mut cursor = None;
    let mut seen = HashSet::new();
    let mut pages = 0;
    let outcome = async {
        loop {
            if pages >= MAX_CATALOG_PAGES {
                return Err(
                    "The Muse Code history catalog exceeds the search scan limit.".to_owned(),
                );
            }
            pages += 1;
            let result = msp::list_sessions(
                &reader.rpc,
                &MuseSessionListParams {
                    cursor,
                    limit: Some(100),
                    ..Default::default()
                },
            )
            .await
            .map_err(|error| error.to_string())?;
            if result.sessions.len() > 200 {
                return Err("Muse Code returned an oversized history page".to_owned());
            }
            catalog.extend(result.sessions);
            if catalog.len() > MAX_CATALOG_SESSIONS {
                return Err(
                    "The Muse Code history catalog exceeds the search scan limit.".to_owned(),
                );
            }
            match result.next_cursor {
                None => return Ok(()),
                Some(next) => {
                    super::validate_opaque(&next, "history cursor", 4096)?;
                    if !seen.insert(next.clone()) {
                        return Err("Muse Code history pagination made no progress".to_owned());
                    }
                    cursor = Some(next);
                }
            }
        }
    }
    .await;
    reader.close().await;
    outcome?;
    Ok(catalog)
}

pub(super) async fn read(
    identity: &NativeSessionIdentity,
) -> Result<ReadNativeSessionResponse, String> {
    let reader = HistoryReader::launch(AgentKind::Muse).await?;
    let result = read_with(&reader.rpc, identity).await;
    reader.close().await;
    result
}

async fn read_with(
    rpc: &synchord_protocol::RpcClient,
    identity: &NativeSessionIdentity,
) -> Result<ReadNativeSessionResponse, String> {
    let result = msp::read_session(
        rpc,
        &MuseSessionReadParams::with_history(&identity.native_session_id),
    )
    .await
    .map_err(|error| error.to_string())?;
    let has_recorded_turns = result.session.turn_count > 0;
    let mut session = summary(result.session)?;
    session.busy |= !result.pending_requests.is_empty();
    let mut notes = Vec::new();
    if session.busy {
        notes.push("This native conversation has an active turn or pending request. Finish it in its current client before continuing here.".into());
    }
    let mut fold = MuseFold::default();
    let complete = match result.history.mode.as_str() {
        "inline" => {
            let items = result
                .history
                .items
                .ok_or("Muse Code omitted inline history items")?;
            for item in items {
                fold.item(item)?;
            }
            true
        }
        "snapshot"
            if result
                .history
                .snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.get("schemaVersion"))
                .and_then(Value::as_u64)
                == Some(1) =>
        {
            // The current genesis producer sometimes omits unrelated state
            // members. Only the version and item array are needed for reading.
            let items = result
                .history
                .snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.pointer("/state/items"))
                .and_then(Value::as_array)
                .ok_or("Muse Code omitted snapshot history items")?;
            for item in items {
                fold.item(item.clone())?;
            }
            true
        }
        // Anchored snapshots contain only a suffix. Unknown snapshot schemas
        // and budget-elided histories must page from the beginning, never
        // silently appear as complete empty histories.
        "none" | "anchoredSnapshot" | "snapshot" => {
            let mut cursor = None;
            let mut cursors = HashSet::new();
            let mut pages = Vec::new();
            let mut bytes = 0usize;
            let mut reached_start = false;
            let mut reached_head = false;
            let mut cut = false;
            for page_index in 0..40 {
                let mut page = msp::read_view_page(
                    rpc,
                    &MuseViewPageParams {
                        session_id: identity.native_session_id.clone(),
                        limit: 500,
                        cursor: cursor.clone(),
                        direction: Some(ViewPageDirection::Backward),
                        anchor: None,
                        timeout: None,
                    },
                )
                .await
                .map_err(|e| e.to_string())?;
                if page.events.len() > 1000 {
                    return Err("Muse Code returned an oversized history view page".into());
                }
                if page_index == 0 {
                    if let Some(boundary) = page
                        .events
                        .iter()
                        .position(|e| e.params.view_cursor == result.view_cursor)
                    {
                        page.events.truncate(boundary + 1);
                        reached_head = true;
                    } else if page.events.is_empty() && page.next_cursor.is_none() {
                        reached_head = !session.busy && !has_recorded_turns;
                    } else {
                        return Err("Muse Code history moved beyond its recorded boundary; refresh before continuing".into());
                    }
                }
                bytes += serde_json::to_vec(&page.events)
                    .map_err(|e| e.to_string())?
                    .len();
                let empty = page.events.is_empty();
                pages.push(page.events);
                let Some(next) = page.next_cursor else {
                    reached_start = true;
                    break;
                };
                if empty || !cursors.insert(next.clone()) {
                    return Err("Muse Code history pagination made no progress".into());
                }
                super::validate_opaque(&next, "history cursor", 4096)?;
                if bytes >= 4 * 1024 * 1024 || page_index == 39 {
                    cut = true;
                    break;
                }
                cursor = Some(next);
            }
            fold.allow_missing_open = cut;
            fold.truncated |= cut;
            for page in pages.into_iter().rev() {
                for event in page {
                    fold.event(
                        &event.method,
                        &serde_json::to_value(&event.params).map_err(|e| e.to_string())?,
                    )?;
                }
            }
            if !reached_head || (!reached_start && !cut) {
                notes.push("Only part of the native history was readable at its recorded boundary. Refresh before importing.".into());
            }
            reached_head && (reached_start || cut)
        }
        _ => return Err("Muse Code returned an unknown history representation".into()),
    };
    let item_cut = fold.truncated;
    let unresolved = !fold.unresolved_deltas.is_empty();
    let (events, projected_notes) = fold.project()?;
    let (events, event_cut) = super::tail::events(events)?;
    let cut = item_cut || event_cut;
    if cut {
        notes.push(super::EARLIER_OMITTED.into());
    }
    if unresolved {
        notes.push("Some native deltas have no retained opening item; their text is unavailable. Refresh before importing.".into());
    }
    let verified = complete && !unresolved;
    notes.extend(projected_notes);
    Ok(ReadNativeSessionResponse {
        truncated: cut && verified,
        session,
        events,
        history_complete: verified && !cut,
        notes,
    })
}
