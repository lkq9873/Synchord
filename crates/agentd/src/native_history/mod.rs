//! Catalog and transcript readers never acquire a live Agent session.
//! Deleting an open Grok conversation sends `_x.ai/session/delete` on the
//! process that already holds it.

pub(crate) mod antigravity;
pub(crate) mod claude;
mod codex;
mod codex_desktop;
mod copies;
mod dispatch;
pub(crate) mod grok;
mod muse;
pub(crate) mod origin;
mod peer;
mod projection;
mod removal;
pub(crate) mod tail;
pub(crate) use dispatch::handle_request;

/// Marks a Codex thread read through a reader of its own, for a conversation
/// whose Agent is not running (`read_marks`); the reader ends with the mark.
pub(crate) async fn mark_codex_thread_read(thread_id: &str) -> Result<bool, String> {
    let reader = peer::HistoryReader::launch(synchord_protocol::AgentKind::Codex).await?;
    let marked = crate::codex_session::mark_thread_read(&reader.rpc, thread_id).await;
    reader.close().await;
    marked
}

pub(super) const EARLIER_OMITTED: &str = "Showing the newest bounded part of native history. Earlier turns or output are omitted from this preview; the Agent's original history and continuation context are unchanged.";

pub(crate) fn preview_events(
    mut events: Vec<synchord_protocol::SessionEvent>,
    truncated: bool,
) -> Vec<synchord_protocol::SessionEvent> {
    if truncated && let Some(first) = events.first().cloned() {
        events.insert(
            1,
            synchord_protocol::SessionEvent {
                event: synchord_protocol::SessionEventKind::Notice {
                    level: synchord_protocol::NoticeLevel::Info,
                    text: EARLIER_OMITTED.into(),
                },
                ..first
            },
        );
    }
    events
}

use synchord_protocol::{
    AgentKind, ListNativeSessionsParams, ListNativeSessionsResponse, NativeHistoryDeletionOffer,
    NativeHistoryOffer, NativeHistoryRemovalKind, NativeSessionIdentity, NativeSessionSummary,
    ReadNativeSessionResponse, SessionTransport,
};

/// `{success: false}` from `_x.ai/session/delete` is a refusal. A missing
/// `success` is accepted, as `{success: true}` is: the vendor answers
/// `{success: true}` for an unknown id too.
pub(crate) fn grok_delete_accepted(reply: serde_json::Value) -> Result<(), String> {
    grok::deleted(reply)
}

/// Subagent directories the vendor delete does not remove. `Ok(true)` means
/// they were removed. `Ok(false)` means this id is not a subagent.
pub(crate) fn grok_purge_subagent(id: &str) -> Result<bool, String> {
    grok::purge_subagent(id)
}

/// Child session directories to remove after the parent's vendor delete.
pub(crate) fn grok_child_session_dirs(parent_id: &str) -> Result<Vec<std::path::PathBuf>, String> {
    grok::child_session_dirs(parent_id)
}

pub(crate) fn grok_remove_child_sessions(paths: &[std::path::PathBuf]) -> Result<(), String> {
    grok::remove_child_sessions(paths)
}

/// Grok Build's own title for a conversation and whose it is, from the
/// conversation's record. Blocking file work.
pub(crate) fn grok_title(
    native_id: &str,
) -> Option<(String, synchord_protocol::SessionTitleSource)> {
    grok::native_title(native_id)
}

pub(crate) fn agents() -> Vec<AgentKind> {
    vec![
        AgentKind::Muse,
        AgentKind::Codex,
        AgentKind::Claude,
        AgentKind::Grok,
        AgentKind::Antigravity,
    ]
}

/// What CLI history offers for `agent` beyond its catalog. The desktop shows
/// what this says, and `list`, `read` and `import` refuse what it does not.
/// Antigravity history is saved read-only or copied into a fresh private server conversation.
pub(crate) fn offer(agent: AgentKind) -> NativeHistoryOffer {
    let antigravity = agent == AgentKind::Antigravity;
    NativeHistoryOffer {
        agent,
        sources: if antigravity { antigravity::offers() } else { Vec::new() },
        // Searched by the Agent or here: Antigravity's catalog, Codex's
        // `thread/search`, Grok's session files, Muse's own titles and
        // transcripts, and Claude Code's transcript titles and message bodies.
        search: antigravity
            || matches!(agent, AgentKind::Codex | AgentKind::Claude | AgentKind::Grok | AgentKind::Muse),
        preview: true,
        resume: !antigravity,
        resume_without_history: false,
        import_read_only: antigravity,
        copy_to_continue: antigravity,
        deletion: match agent {
            AgentKind::Codex | AgentKind::Claude | AgentKind::Grok | AgentKind::Muse => {
                Some(NativeHistoryDeletionOffer {
                    operation: NativeHistoryRemovalKind::Delete,
                    reversible: false,
                    requires_native_clients_closed: agent == AgentKind::Claude,
                    requires_closed_here: matches!(
                        agent,
                        AgentKind::Codex | AgentKind::Claude | AgentKind::Muse
                    ),
                    description: match agent {
                        AgentKind::Codex => "Delete the selected Codex rollout and native history entry; Synchord's saved conversation remains",
                        AgentKind::Claude => "Delete this Claude Code transcript and its subagent transcripts; project memory and auxiliary history remain",
                        AgentKind::Muse => "Delete this Muse Code conversation and its cached transcript view; Synchord's saved conversation remains",
                        _ => "Delete this Grok Build conversation through its native owner; Synchord's saved conversation remains",
                    }.into(),
                })
            }
            _ => None,
        },
        deletion_unavailable_reason: match agent {
            AgentKind::Antigravity => Some(removal::ANTIGRAVITY_UNAVAILABLE.into()),
            _ => None,
        },
        hidden_rows: agent == AgentKind::Claude,
    }
}

pub(crate) fn offers(state: &crate::ServerState) -> Vec<NativeHistoryOffer> {
    agents()
        .into_iter()
        .map(|agent| {
            let mut result = offer(agent);
            if agent == AgentKind::Codex && codex_desktop::location(state).is_ok() {
                result.sources = codex_desktop::offers(&result);
            }
            if agent == AgentKind::Claude && claude::desktop_location(state).is_some() {
                result.sources = claude::offers(&result);
            }
            if agent == AgentKind::Antigravity && antigravity::desktop_location(state).is_some() {
                result.sources.push(antigravity::remote_offer());
            }
            result
        })
        .collect()
}

const MAX_CLAIMED_NATIVE_SESSION_IDS: usize = 50_000;

pub(crate) fn configure_locations(
    state: &crate::ServerState,
    locations: Vec<synchord_protocol::NativeHistoryLocation>,
) -> Result<(), String> {
    let mut seen = std::collections::HashSet::new();
    if locations.len() > 4
        || locations.iter().any(|p| {
            let known = match p.agent {
                AgentKind::Codex | AgentKind::Antigravity => p.source_id == "desktop",
                AgentKind::Claude => {
                    p.source_id == "desktop" || p.source_id == claude::DESKTOP_LIST_LOCATION
                }
                _ => false,
            };
            !known
                || !std::path::Path::new(p.directory.as_str()).is_absolute()
                || !seen.insert((p.agent, p.source_id.clone()))
        })
    {
        return Err("Native history locations support one host-provided desktop store per Agent (Codex, Antigravity, Claude Code), each with an absolute Agent path".into());
    }
    for location in &locations {
        if location.claimed_native_session_ids.len() > MAX_CLAIMED_NATIVE_SESSION_IDS {
            return Err(format!(
                "Native history location claimedNativeSessionIds accepts at most {MAX_CLAIMED_NATIVE_SESSION_IDS} entries"
            ));
        }
        for id in &location.claimed_native_session_ids {
            validate_opaque(id, "claimed native session ID", 1024)?;
        }
    }
    *state
        .native_history_locations
        .lock()
        .expect("history locations poisoned") = locations;
    Ok(())
}

pub(crate) fn validate_identity(identity: &NativeSessionIdentity) -> Result<(), String> {
    if !matches!(
        (identity.agent, identity.transport),
        (AgentKind::Muse, SessionTransport::Msp)
            | (AgentKind::Codex, SessionTransport::Native)
            | (AgentKind::Claude, SessionTransport::Native)
            | (AgentKind::Grok, SessionTransport::Acp)
            | (AgentKind::Antigravity, SessionTransport::Native)
            | (AgentKind::Antigravity, SessionTransport::AntigravityServer)
    ) {
        return Err("Native history is not available for this Agent transport".into());
    }
    validate_opaque(&identity.native_session_id, "native session ID", 1024)
}

pub(crate) fn validate_opaque(value: &str, name: &str, maximum: usize) -> Result<(), String> {
    if value.is_empty() || value.len() > maximum || value.chars().any(char::is_control) {
        return Err(format!("Invalid {name}"));
    }
    Ok(())
}

pub(crate) async fn list(
    state: &crate::ServerState,
    params: ListNativeSessionsParams,
) -> Result<ListNativeSessionsResponse, String> {
    if let Some(cursor) = &params.cursor {
        validate_opaque(cursor, "history cursor", 4096)?;
    }
    if !matches!(params.agent, AgentKind::Antigravity | AgentKind::Claude)
        && params.source_id.is_some()
    {
        return Err("This Agent has only its default history source".into());
    }
    if !offer(params.agent).search
        && params
            .query
            .as_deref()
            .is_some_and(|query| !query.trim().is_empty())
    {
        return Err("Searching this Agent's history is not available".into());
    }
    match params.agent {
        AgentKind::Antigravity => {
            antigravity::list(
                params.cursor,
                params.query,
                params.source_id,
                antigravity::desktop_location(state),
            )
            .await
        }
        AgentKind::Muse => muse::list(params.cursor, params.query).await,
        AgentKind::Codex => codex::list(params.cursor, params.query).await,
        AgentKind::Claude => {
            let listing = claude::Listing::of(
                state,
                params.include_hidden,
                params.source_id.as_deref() == Some("desktop"),
            )
            .await;
            claude::list(
                params.cursor,
                params.query,
                params.source_id,
                claude::desktop_location(state),
                listing,
            )
            .await
        }
        AgentKind::Grok => grok::list(params.cursor, params.query).await,
    }
}

pub(crate) async fn read(
    state: &crate::ServerState,
    identity: &NativeSessionIdentity,
) -> Result<ReadNativeSessionResponse, String> {
    validate_identity(identity)?;
    match identity.agent {
        AgentKind::Antigravity => {
            antigravity::read(identity, antigravity::desktop_location(state)).await
        }
        AgentKind::Muse => muse::read(identity).await,
        AgentKind::Codex => codex::read(identity).await,
        AgentKind::Claude => claude::read(identity, claude::desktop_location(state)).await,
        AgentKind::Grok => match grok::read(identity).await {
            Ok(read) => Ok(read),
            Err(grok::Unread::Failed(error)) => Err(error),
            Err(grok::Unread::Held { session, pid }) => {
                let open = state
                    .sessions
                    .lock()
                    .await
                    .iter()
                    .find(|(_, open)| {
                        open.agent().id == AgentKind::Grok
                            && open.native_session_id() == identity.native_session_id
                    })
                    .map(|(id, _)| id.clone());
                match open {
                    Some(id) => own_record(state, *session, id).await,
                    None => Err(grok::held_elsewhere(pid)),
                }
            }
        },
    }
}

const OWN_RECORD: &str = "This conversation is open in Synchord, and Grok Build 2.x opens a conversation in one process at a time. What is shown here is Synchord's own record of it.";

/// A conversation open here, as Synchord recorded it, where its Agent lets no
/// other process read it.
async fn own_record(
    state: &crate::ServerState,
    session: NativeSessionSummary,
    id: synchord_protocol::SessionId,
) -> Result<ReadNativeSessionResponse, String> {
    let root = state.durable_store.lock().await.root().to_path_buf();
    let (events, cut) = tokio::task::spawn_blocking(move || {
        let mut page = crate::event_journal::EventJournal::read_passive_all(&root, &id)
            .map_err(|error| error.to_string())?;
        crate::acp_session::fill_grok_journaled_kinds(&mut page.events);
        let omitted = page.compacted_prefix_omitted;
        let (events, cut) = tail::events(page.events)?;
        Ok::<_, String>((detached(events)?, cut || omitted))
    })
    .await
    .map_err(|error| error.to_string())??;
    let mut notes = vec![OWN_RECORD.to_owned()];
    if cut {
        notes.push(EARLIER_OMITTED.to_owned());
    }
    Ok(ReadNativeSessionResponse {
        session,
        events,
        truncated: cut,
        history_complete: !cut,
        notes,
    })
}

/// A live conversation's events as a preview has them: their id is no handle
/// to it, and nothing offers to read more of it by that id.
fn detached(
    events: Vec<synchord_protocol::SessionEvent>,
) -> Result<Vec<synchord_protocol::SessionEvent>, String> {
    fn without_offers(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Object(fields) => {
                fields.remove("outputReadable");
                fields.values_mut().for_each(without_offers);
            }
            serde_json::Value::Array(values) => values.iter_mut().for_each(without_offers),
            _ => {}
        }
    }
    let preview = synchord_protocol::SessionId::parse("native-history-preview").expect("static ID");
    events
        .into_iter()
        .map(|event| {
            let mut kind = serde_json::to_value(&event.event).map_err(|error| error.to_string())?;
            without_offers(&mut kind);
            Ok(synchord_protocol::SessionEvent {
                session_id: preview.clone(),
                event: serde_json::from_value(kind).map_err(|error| error.to_string())?,
                ..event
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A preview's ids are not live handles, so what a live conversation
    /// offers to read by its id is not offered in one.
    #[test]
    fn a_live_conversations_events_lose_its_handles_in_a_preview() {
        let live: Vec<synchord_protocol::SessionEvent> =
            serde_json::from_value(serde_json::json!([
                {"sessionId": "live", "seq": 7, "turnId": "turn", "event": {
                    "type": "tool_call", "tool_call_id": "call", "title": "Run it",
                    "status": "completed", "detail": {"type": "command", "command": "run it",
                        "output": {"text": "the start of it", "omittedBytes": 10,
                            "outputReadable": true}}}},
                {"sessionId": "live", "seq": 8, "turnId": "turn",
                    "event": {"type": "agent_message_chunk", "text": "kept"}}
            ]))
            .unwrap();
        let live_text = serde_json::to_string(&live).unwrap();
        assert!(live_text.contains("outputReadable"), "{live_text}");
        let shown = detached(live).unwrap();
        let text = serde_json::to_string(&shown).unwrap();
        assert!(!text.contains("outputReadable"), "{text}");
        assert!(text.contains("the start of it") && text.contains("omittedBytes"));
        assert!(
            shown
                .iter()
                .all(|event| event.session_id.as_str() == "native-history-preview")
        );
        assert_eq!([shown[0].seq, shown[1].seq], [7, 8]);
    }

    /// The desktop deletes from the offer alone: Muse advertises the
    /// file removal its own lane measured, irreversible, only once
    /// Synchord holds nothing of the conversation.
    #[test]
    fn muse_advertises_file_deletion() {
        let offer = offer(AgentKind::Muse);
        let deletion = offer.deletion.unwrap();
        assert_eq!(deletion.operation, NativeHistoryRemovalKind::Delete);
        assert!(!deletion.reversible);
        assert!(deletion.requires_closed_here);
        assert!(!deletion.requires_native_clients_closed);
        assert!(offer.deletion_unavailable_reason.is_none());
    }

    #[test]
    fn all_five_agents_offer_native_history_search() {
        assert!(offer(AgentKind::Grok).search);
        assert!(offer(AgentKind::Muse).search);
        assert!(offer(AgentKind::Claude).search);
        assert!(offer(AgentKind::Codex).search);
        assert!(offer(AgentKind::Antigravity).search);
    }
}
