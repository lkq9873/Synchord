//! Title provenance and conservative automatic updates. Native adapters can
//! suggest their title without changing public event history.
pub(crate) mod metadata;

use crate::ServerState;
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex, Weak},
    time::Duration,
};
use synchord_protocol::{AgentKind, SessionEventKind, SessionId, SessionTitleSource, TurnStatus};
struct Owner {
    state: Weak<ServerState>,
    task: tokio::task::AbortHandle,
}
static OWNERS: LazyLock<Mutex<HashMap<SessionId, Owner>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Native adapters can publish their attested title when the Agent itself
/// announces one (Grok Build's `session_info_update`). This channel does not
/// invent a session event or mutate its replay.
pub(crate) fn native_title_changed(id: &SessionId, title: String, source: SessionTitleSource) {
    let owner = OWNERS
        .lock()
        .expect("title owners lock")
        .get(id)
        .and_then(|o| o.state.upgrade());
    if let Some(state) = owner {
        let id = id.clone();
        tokio::spawn(async move {
            apply(&state, &id, title, source).await;
        });
    }
}

pub(crate) fn stop(id: &SessionId) {
    if let Some(owner) = OWNERS.lock().expect("title owners lock").remove(id) {
        owner.task.abort();
    }
}

pub(crate) fn watch(state: &Arc<ServerState>, id: &SessionId, new_history: bool) {
    // Evaluators generate only their verdict/findings, with no extra title turn.
    if state.runs.is_reader(id) {
        return;
    }
    let mut owners = OWNERS.lock().expect("title owners lock");
    owners.retain(|_, o| {
        let keep = o.state.strong_count() > 0 && !o.task.is_finished();
        if !keep {
            o.task.abort();
        }
        keep
    });
    if owners.get(id).is_some_and(|o| o.state.strong_count() > 0) {
        return;
    }

    let mut tap = crate::event_tap::filtered(
        id,
        Some(|event| {
            matches!(
                event.event,
                SessionEventKind::TurnStarted { .. }
                    | SessionEventKind::TurnCompleted { .. }
                    | SessionEventKind::AgentExited { .. }
            )
        }),
    );
    let owner = Arc::downgrade(state);
    let watched = id.clone();
    let id = id.clone();
    let task = tokio::spawn(async move {
        let mut started = false;
        let mut asked = false;
        let mut jobs = tokio::task::JoinSet::new();
        loop {
            let event = tokio::select! {
                event = tap.recv() => { let Some(event)=event else { break }; event },
                _ = jobs.join_next(), if !jobs.is_empty() => continue,
            };
            if matches!(event.event, SessionEventKind::AgentExited { .. }) {
                break;
            }
            let Some(state) = owner.upgrade() else { break };
            let Some(session) = state.sessions.lock().await.get(&id).cloned() else {
                break;
            };
            match event.event {
                // A turn the Agent began itself says nothing of the person's.
                SessionEventKind::TurnStarted {
                    prompt,
                    skill,
                    origin: None,
                    ..
                } => {
                    if skill.is_none() && crate::session::user_shell_command(&prompt).is_some() {
                        continue;
                    }
                    // The first words name a conversation that has no name
                    // yet, wherever it was begun: the desktop said so itself,
                    // a phone did not, and its conversation stayed untitled
                    // there. A skill is said as the
                    // desktop says it, before its words.
                    if !started {
                        started = true;
                        let opening = match &skill {
                            Some(skill) => format!("/{} {prompt}", skill.name),
                            None => prompt.clone(),
                        };
                        derive(&state, &id, &opening).await;
                        if session.agent().id == AgentKind::Antigravity {
                            let state = state.clone();
                            let id = id.clone();
                            let session = session.clone();
                            jobs.spawn(async move { read_early(&state, &id, &session).await });
                        }
                    }
                    // Those that name no conversation by themselves here are
                    // asked once, from the first prompt alone, as it is sent:
                    // a first turn can run for hours, and the title waited
                    // for its end. Claude Code is asked
                    // for its own, as its desktop app asks; print mode never
                    // names one.
                    if new_history
                        && !asked
                        && !prompt.trim().starts_with('/')
                        && matches!(
                            session.agent().id,
                            AgentKind::Codex | AgentKind::Muse | AgentKind::Claude
                        )
                    {
                        asked = true;
                        let excerpt: String = prompt.chars().take(320).collect();
                        let state = state.clone();
                        let id = id.clone();
                        jobs.spawn(async move { generate(&state, &id, &session, &excerpt).await });
                    }
                }
                SessionEventKind::TurnCompleted {
                    status: TurnStatus::Completed,
                    ..
                } => {
                    let state = state.clone();
                    let id = id.clone();
                    jobs.spawn(async move {
                        // A title the Agent gives is the title. One it only
                        // derived (Muse Code's is the first prompt) adds
                        // nothing to the first words already kept.
                        if let Ok(Some((title, source))) = session.native_title().await
                            && source != SessionTitleSource::Derived
                        {
                            apply(&state, &id, title, source).await;
                        }
                    });
                }
                _ => {}
            }
        }
    });
    owners.insert(
        watched,
        Owner {
            state: Arc::downgrade(state),
            task: task.abort_handle(),
        },
    );
}

/// Antigravity names a conversation at its first step, long before a first
/// turn that runs for hours ends: the lane's conversation of 2026-10-16 had
/// its name in Antigravity's own list while its first turn was still at
/// work, and kept its first words here, the name being read only at a turn's
/// end. So it is read a few times while the first turn runs, until it comes.
const EARLY_READS: [Duration; 6] = [
    Duration::from_secs(3),
    Duration::from_secs(5),
    Duration::from_secs(10),
    Duration::from_secs(15),
    Duration::from_secs(30),
    Duration::from_secs(60),
];

async fn read_early(
    state: &Arc<ServerState>,
    id: &SessionId,
    session: &crate::session::SessionHandle,
) {
    for wait in EARLY_READS {
        tokio::time::sleep(wait).await;
        if let Ok(Some((title, source))) = session.native_title().await
            && source != SessionTitleSource::Derived
        {
            apply(state, id, title, source).await;
            return;
        }
    }
}

/// One title asked of the conversation's own Agent (Codex, Claude Code) or of
/// Muse Code, unless the person's choice says not to or someone has named it.
async fn generate(
    state: &Arc<ServerState>,
    id: &SessionId,
    session: &crate::session::SessionHandle,
    prompt: &str,
) {
    let (claimed, root) = {
        let store = state.durable_store.lock().await;
        (
            store.claim_title_generation(id).unwrap_or(false),
            store.root().to_path_buf(),
        )
    };
    if !claimed {
        return;
    }
    // The person's model for it, or none: the Agent's least, at its lowest
    // effort.
    let models = metadata::title_models(&root);
    let title = if session.agent().id == AgentKind::Muse {
        crate::muse_title::generate(
            std::path::Path::new(&crate::agent_registry::launch_for(AgentKind::Muse).command),
            &root.join("conversation-titles").join("muse-workspace"),
            prompt,
            &models.muse.unwrap_or_default(),
        )
        .await
    } else {
        session
            .generate_title(prompt, &models.codex.unwrap_or_default())
            .await
    };
    // Claude Code's is its own, kept in its transcript as it keeps a title
    // it gives in its desktop app; the others are asked of a model.
    let source = if session.agent().id == AgentKind::Claude {
        SessionTitleSource::Agent
    } else {
        SessionTitleSource::Generated
    };
    if let Ok(Some(title)) = title {
        apply(state, id, title, source).await;
    }
}

/// The first prompt's first words, as the desktop takes them
/// (`sessionTitle.ts`): spaces run together, at most 64 characters.
pub(crate) fn first_words(prompt: &str) -> String {
    let collapsed = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed
        .chars()
        .take(64)
        .collect::<String>()
        .trim()
        .to_owned()
}

async fn derive(state: &ServerState, id: &SessionId, prompt: &str) {
    let derived = state
        .durable_store
        .lock()
        .await
        .derive_title_if_untitled(id, first_words(prompt));
    if let Ok(Some(session)) = derived
        && !session.title.is_empty()
    {
        notify(state, id, session.title, SessionTitleSource::Derived).await;
    }
}

async fn notify(state: &ServerState, id: &SessionId, title: String, source: SessionTitleSource) {
    let _ = state
        .desktop
        .notify(
            "session.titleChanged",
            serde_json::to_value(synchord_protocol::SessionTitleChangedNotification {
                session_id: id.clone(),
                title,
                title_source: source,
            })
            .expect("title notification serializes"),
        )
        .await;
}

async fn apply(state: &ServerState, id: &SessionId, title: String, source: SessionTitleSource) {
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut title = title;
    while title.len() > 256 {
        title.pop();
    }
    if title.is_empty() {
        return;
    }
    let updated = state
        .durable_store
        .lock()
        .await
        .suggest_title(id, title, source);
    if let Ok(Some(session)) = updated {
        notify(state, id, session.title, source).await;
    }
}
