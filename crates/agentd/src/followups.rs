//! Shared follow-up preparation. The Synchord queue, not a native auto-drainer,
//! owns scheduling and the queue's attachment lifetime.
use crate::{
    ServerState, queued_attachments::Store, queued_mentions::Store as MentionStore,
    session::SessionHandle,
};
use std::sync::Arc;
use synchord_protocol::{
    AgentKind, ContextMention, QueuedPrompt, SessionId, SessionTransport, SteerTurnParams,
    TurnAttachment, TurnId,
};

pub(crate) async fn validate_queue(
    state: &ServerState,
    id: &SessionId,
    prompt: &str,
    attachments: &[TurnAttachment],
) -> Result<(), String> {
    let prepared =
        crate::attachments::PreparedTurn::with_skill(prompt.into(), attachments.to_vec(), None)?;
    let workspace = state
        .durable_store
        .lock()
        .await
        .session(id)
        .ok_or("Conversation not found")?
        .workspace_path
        .clone();
    crate::workspace::validate_attachment_references(
        std::path::Path::new(workspace.as_str()),
        &prepared.workspace_references(),
    )
    .map_err(|e| e.to_string())
}

pub(crate) fn validate_prompt_with_mentions(
    prompt: &str,
    skill_selected: bool,
) -> Result<(), String> {
    if !skill_selected {
        if crate::session::user_shell_command(prompt).is_some() {
            return Err("Shell commands take no @ context mentions.".into());
        }
        if crate::antigravity_server::mentions::is_local_slash_command(prompt) {
            return Err("Local slash commands take no @ context mentions.".into());
        }
    }
    Ok(())
}

pub(crate) async fn validate_queued_mentions(
    state: &ServerState,
    id: &SessionId,
    prompt: &str,
    skill_selected: bool,
    mentions: &[ContextMention],
) -> Result<(), String> {
    if mentions.is_empty() {
        return Ok(());
    }
    if mentions.len() > crate::antigravity_server::mentions::MAX_MENTIONS_PER_TURN {
        return Err(format!(
            "At most {} @ context mentions may be attached to one message.",
            crate::antigravity_server::mentions::MAX_MENTIONS_PER_TURN
        ));
    }
    let (agent, transport, attached, native_id) = {
        let store = state.durable_store.lock().await;
        let session = store.session(id).ok_or("Conversation not found")?;
        (
            session.agent,
            session.effective_transport(),
            session.attached_to.is_some(),
            session.native_session_id.clone(),
        )
    };
    if agent != AgentKind::Antigravity || transport != SessionTransport::AntigravityServer {
        return Err(
            "Structured @ context mentions are currently supported only for Antigravity server sessions."
                .into(),
        );
    }
    if attached {
        return Err("Saved side conversations accept text questions only.".into());
    }
    validate_prompt_with_mentions(prompt, skill_selected)?;
    for mention in mentions {
        let summary = crate::antigravity_server::mentions::validate_and_summarize_mention(mention)?;
        if matches!(mention, ContextMention::Conversation { .. }) && summary.id == native_id {
            return Err("Cannot @ mention the current conversation itself.".into());
        }
    }
    let live = state.sessions.lock().await.get(id).cloned();
    if let Some(SessionHandle::AntigravityServer(session)) = live {
        session.validate_mentions(mentions).await?;
    }
    Ok(())
}

pub(crate) async fn load(
    state: &ServerState,
    id: &SessionId,
    queued: &QueuedPrompt,
) -> Result<Vec<TurnAttachment>, String> {
    Store::new(state.durable_store.lock().await.root(), id).load(&queued.attachments)
}

pub(crate) async fn load_mentions(
    state: &ServerState,
    id: &SessionId,
    queued: &QueuedPrompt,
) -> Result<Vec<ContextMention>, String> {
    MentionStore::new(state.durable_store.lock().await.root(), id).load(&queued.mentions)
}

pub(crate) async fn release(state: &ServerState, id: &SessionId, queued: &QueuedPrompt) {
    let root = state.durable_store.lock().await.root().to_path_buf();
    Store::new(&root, id).remove(&queued.attachments);
    MentionStore::new(&root, id).remove(&queued.mentions);
}

pub(crate) async fn resolve(
    state: &ServerState,
    id: &SessionId,
    mut attachments: Vec<TurnAttachment>,
    ids: &[String],
) -> Result<Vec<TurnAttachment>, String> {
    if attachments.len().saturating_add(ids.len()) > 8 {
        return Err("A follow-up supports at most 8 attachments".into());
    }
    if ids.is_empty() {
        return Ok(attachments);
    }
    let store = state.durable_store.lock().await;
    let session = store.session(id).ok_or("Conversation not found")?;
    let owned = Store::new(store.root(), id);
    for attachment in ids {
        let reference = session
            .queued_prompts
            .iter()
            .flat_map(|q| &q.attachments)
            .find(|r| &r.id == attachment)
            .ok_or("Attachment is not owned by this conversation's queue")?;
        attachments.extend(owned.load(std::slice::from_ref(reference))?);
    }
    Ok(attachments)
}

pub(crate) async fn steer(
    state: &ServerState,
    session: &SessionHandle,
    params: SteerTurnParams,
) -> Result<bool, String> {
    let snapshot = session.snapshot().await;
    let skill = session.resolve_skill(params.skill).await?;
    let mut prepared =
        crate::attachments::PreparedTurn::with_skill(params.prompt, params.attachments, skill)?;
    prepared.mentions = params.mentions;
    crate::workspace::validate_attachment_references(
        std::path::Path::new(snapshot.workspace_path.as_str()),
        &prepared.workspace_references(),
    )
    .map_err(|e| e.to_string())?;
    let root = state.durable_store.lock().await.root().to_path_buf();
    let pictures = crate::tool_images::ToolImageStore::new(&root, &params.session_id);
    prepared.keep_images(&pictures);
    let kept = prepared.kept_images();
    let result = session.steer_turn(&params.turn_id, prepared).await;
    if !matches!(result, Ok(true)) {
        for id in kept {
            pictures.remove(&id);
        }
    }
    result
}

pub(crate) async fn steer_queued(
    state: &ServerState,
    session: &SessionHandle,
    id: &SessionId,
    turn: &TurnId,
    queued: &QueuedPrompt,
) -> Result<bool, String> {
    let attachments = load(state, id, queued).await?;
    let mentions = load_mentions(state, id, queued).await?;
    steer(
        state,
        session,
        SteerTurnParams {
            session_id: id.clone(),
            turn_id: turn.clone(),
            prompt: queued.prompt.clone(),
            skill: queued.skill.as_ref().map(|s| s.reference.clone()),
            attachments,
            attachment_ids: Vec::new(),
            mentions,
        },
    )
    .await
}

pub(crate) async fn read_queued(
    client: &synchord_protocol::RpcClient,
    state: &Arc<ServerState>,
    request: synchord_protocol::RpcRequest,
) -> crate::RequestOutcome {
    let result = async {
        let params: synchord_protocol::ReadQueuedAttachmentsParams =
            serde_json::from_value(request.params).map_err(|e| e.to_string())?;
        let store = state.durable_store.lock().await;
        let queued = store
            .session(&params.session_id)
            .and_then(|s| s.queued_prompts.iter().find(|q| q.id == params.queued_id))
            .ok_or("Queued prompt not found")?;
        let attachments = Store::new(store.root(), &params.session_id).load(&queued.attachments)?;
        serde_json::to_value(synchord_protocol::ReadQueuedAttachmentsResponse { attachments })
            .map_err(|e| e.to_string())
    }
    .await;
    match result {
        Ok(value) => client.respond_success(request.id, value).await?,
        Err(error) => client.respond_error(request.id, -32602, error).await?,
    }
    Ok(true)
}
