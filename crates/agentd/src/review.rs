//! Cross-Agent review (stage 5). The user asks a conversation on another Agent
//! to review one conversation's work: Synchord takes the implementer's
//! revision, diff, checks and turns (`evidence`), sends them after the user's
//! brief as the reviewer's next turn, records the relationship and each round
//! (`record`), and follows the reviewer's turn until it ends. The user gives
//! the findings back to the implementer as a turn Synchord begins there
//! (`findings`). Nothing here starts on its own: every round, and every
//! return, is the user's request.
pub(crate) mod evidence;
mod findings;
mod record;

use std::path::Path;
use std::sync::{Arc, Weak};
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde_json::Value;
use synchord_protocol::{
    AgentKind, AgentPath, CreateSessionParams, ListReviewsParams, ListReviewsResponse,
    MAX_REVIEW_BRIEF_CHARS, MAX_REVIEW_NOTE_CHARS, NextReviewRoundParams, PrepareReviewParams,
    PrepareReviewResponse, ReadReviewFindingsParams, ReadReviewFreshnessParams,
    RequestReviewParams, ReturnReviewParams, Review, ReviewChangedNotification, ReviewEvidence,
    ReviewFindings, ReviewFreshness, ReviewId, ReviewResponse, ReviewRound, ReviewStaleness,
    ReviewStatus, ReviewerChoice, RpcClient, RpcRequest, SessionId, SessionRuntimeState,
    StopReviewParams, TurnId, TurnOrigin, TurnStatus,
};

pub(crate) use record::{DIRECTORY as RECORDS_DIRECTORY, Reviews, prune_except};

use crate::ServerState;
use crate::persistence::StoredSessionIdentity;
use record::now_unix_ms;

const WATCH_INTERVAL: Duration = Duration::from_millis(200);
/// The reviewer's final reply as the desktop reads it, head and tail.
const FINDINGS_LIMIT: usize = 24 * 1024;
/// The brief as a round keeps it; the whole brief is in the reviewer's
/// conversation.
const BRIEF_KEPT: usize = 4 * 1024;
const TITLE_CHARS: usize = 80;

const INVALID_PARAMS: i32 = -32602;
const NOT_FOUND: i32 = -32004;
const NOT_LIVE: i32 = -32001;
const INTERNAL: i32 = -32603;
const BUSY: i32 = -32021;
/// The workspace changed between the evidence the user saw and the request.
pub(crate) const PREPARED_EVIDENCE_STALE: i32 = -32041;
/// The work left the revision a round reviewed: its findings are not
/// returned unless the user returns them marked so.
pub(crate) const REVIEW_STALE: i32 = -32042;
/// Changed files a stale refusal names.
const STALE_NAMED: usize = 5;

type Answer = Result<Value, (i32, String)>;

pub(crate) async fn handle_request(
    client: &RpcClient,
    state: &Arc<ServerState>,
    request: RpcRequest,
) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    let answer = match request.method.as_str() {
        "review.list" => list(state, request.params).await,
        "review.prepare" => prepare(state, request.params).await,
        "review.request" => request_review(state, client, request.params).await,
        "review.stop" => stop(state, request.params).await,
        "review.findings" => read_findings(state, request.params).await,
        "review.return" => return_findings(state, request.params).await,
        "review.next" => next_round(state, request.params).await,
        "review.freshness" => freshness(state, request.params).await,
        other => Err((-32601, format!("unknown method {other}"))),
    };
    match answer {
        Ok(value) => client.respond_success(request.id, value).await?,
        Err((code, message)) => client.respond_error(request.id, code, message).await?,
    }
    Ok(true)
}

fn parse<T: DeserializeOwned>(params: Value) -> Result<T, (i32, String)> {
    serde_json::from_value(params)
        .map_err(|error| (INVALID_PARAMS, format!("invalid params: {error}")))
}

fn to_value(value: impl serde::Serialize) -> Answer {
    serde_json::to_value(value).map_err(|error| (INTERNAL, error.to_string()))
}

/// Every review that one of its conversations still has, or those
/// `session_id` takes part in.
async fn list(state: &Arc<ServerState>, params: Value) -> Answer {
    let params: ListReviewsParams = parse(params)?;
    let store = state.durable_store.lock().await;
    let reviews = state
        .reviews
        .all()
        .into_iter()
        .filter(|review| {
            store.contains_session(&review.implementer_session_id)
                || store.contains_session(&review.reviewer_session_id)
        })
        .filter(|review| {
            params.session_id.as_ref().is_none_or(|session| {
                &review.implementer_session_id == session || &review.reviewer_session_id == session
            })
        })
        .collect();
    to_value(ListReviewsResponse { reviews })
}

/// The implementer's record, and where its Agent works: its own team
/// worktree while it has one, else its workspace.
async fn implementer(
    state: &Arc<ServerState>,
    session: &SessionId,
) -> Result<(StoredSessionIdentity, AgentPath), (i32, String)> {
    let stored = state
        .durable_store
        .lock()
        .await
        .session(session)
        .cloned()
        .ok_or((NOT_FOUND, "durable session not found".to_owned()))?;
    let launch = crate::team::launch_workspace(state, &stored);
    Ok((stored, launch))
}

/// The round a review's next round follows: its latest that reviewed.
fn reviewed_round(review: &Review) -> Option<&ReviewRound> {
    review.rounds.iter().rev().find(|round| {
        matches!(
            round.status,
            ReviewStatus::FindingsReady | ReviewStatus::Returned
        )
    })
}

/// The evidence of the implementer's work as it is now: a new review's
/// first round, or `review`'s next, which runs from the revision its last
/// reviewed round saw.
async fn capture(
    state: &Arc<ServerState>,
    stored: &StoredSessionIdentity,
    launch: &AgentPath,
    review: Option<&Review>,
) -> (ReviewEvidence, String) {
    let round = review
        .and_then(|review| review.rounds.last())
        .map_or(1, |round| round.round + 1);
    let earlier = review.and_then(reviewed_round);
    let since = earlier.and_then(|round| round.evidence.revision.tree.clone());
    let workspace =
        evidence::workspace_state(Path::new(launch.as_str()), since.as_deref(), true).await;
    let root = state.durable_store.lock().await.root().to_path_buf();
    let session = stored.session_id.clone();
    let cut = earlier.map(|round| (round.returned_turn_id.clone(), round.requested_at_unix_ms));
    let conversation = tokio::task::spawn_blocking(move || {
        let events = crate::event_journal::read_session(&root, &session);
        let events = match &cut {
            Some((returned, requested_at)) => {
                evidence::events_since(events, returned.as_ref(), *requested_at)
            }
            None => events,
        };
        evidence::conversation_evidence(&events)
    })
    .await
    .unwrap_or_default();
    let previous = earlier.map(|round| evidence::Previous {
        round: round.round,
        returned: round.status == ReviewStatus::Returned,
        tree: round.evidence.revision.tree.as_deref(),
    });
    let title = if stored.title().trim().is_empty() {
        "Untitled"
    } else {
        stored.title()
    };
    evidence::compose(
        round,
        &evidence::Implementer {
            agent: agent_name(stored.agent),
            title,
        },
        launch.as_str(),
        &workspace,
        &conversation,
        previous.as_ref(),
    )
}

async fn prepare(state: &Arc<ServerState>, params: Value) -> Answer {
    let params: PrepareReviewParams = parse(params)?;
    let (stored, launch) = implementer(state, &params.session_id).await?;
    let review = match &params.review_id {
        Some(id) => Some(
            state
                .reviews
                .get(id)
                .filter(|review| review.implementer_session_id == stored.session_id)
                .ok_or((NOT_FOUND, "The review was not found.".to_owned()))?,
        ),
        None => None,
    };
    let (evidence, evidence_text) = capture(state, &stored, &launch, review.as_ref()).await;
    to_value(PrepareReviewResponse {
        evidence,
        evidence_text,
    })
}

/// Why a brief cannot be sent as it is.
fn brief_problem(brief: &str) -> Option<&'static str> {
    if brief.is_empty() {
        return Some("A review needs a brief: what to look at and what to report.");
    }
    if brief.chars().count() > MAX_REVIEW_BRIEF_CHARS {
        return Some("The brief is longer than 16,000 characters.");
    }
    None
}

async fn live(state: &ServerState, session: &SessionId) -> Option<crate::session::SessionHandle> {
    state.sessions.lock().await.get(session).cloned()
}

async fn running(state: &ServerState, session: &SessionId) -> bool {
    match live(state, session).await {
        Some(handle) => handle
            .snapshot()
            .await
            .turns
            .iter()
            .any(|turn| turn.status == TurnStatus::Running),
        None => false,
    }
}

async fn request_review(state: &Arc<ServerState>, client: &RpcClient, params: Value) -> Answer {
    let params: RequestReviewParams = parse(params)?;
    let brief = params.brief.trim().to_owned();
    if let Some(problem) = brief_problem(&brief) {
        return Err((INVALID_PARAMS, problem.to_owned()));
    }
    let (stored, launch) = implementer(state, &params.session_id).await?;
    // The work stands still while it is looked at.
    if running(state, &stored.session_id).await {
        return Err((
            BUSY,
            "Wait for this conversation's turn to finish before asking for a review.".to_owned(),
        ));
    }
    if let ReviewerChoice::Existing { session_id } = &params.reviewer {
        if session_id == &stored.session_id {
            return Err((
                INVALID_PARAMS,
                "A conversation cannot review itself.".to_owned(),
            ));
        }
        if !state
            .durable_store
            .lock()
            .await
            .contains_session(session_id)
        {
            return Err((
                NOT_FOUND,
                "The reviewer's conversation was not found.".to_owned(),
            ));
        }
        // Opened from its record, its Agent starts when it is used:
        // the desktop starts it before asking.
        if live(state, session_id).await.is_none() {
            return Err((
                NOT_LIVE,
                "The reviewer's conversation is not running; open it first.".to_owned(),
            ));
        }
    }
    let (evidence, evidence_text) = capture(state, &stored, &launch, None).await;
    if let Some(expected) = &params.expected_workspace_tree
        && evidence.revision.workspace_tree.as_ref() != Some(expected)
    {
        return Err((
            PREPARED_EVIDENCE_STALE,
            "The workspace changed since its evidence was shown. Look at it again before sending."
                .to_owned(),
        ));
    }
    let (reviewer, reviewer_agent, created) = match params.reviewer {
        ReviewerChoice::Existing { session_id } => {
            let agent = state
                .durable_store
                .lock()
                .await
                .session(&session_id)
                .map(|stored| stored.agent)
                .ok_or((
                    NOT_FOUND,
                    "The reviewer's conversation was not found.".to_owned(),
                ))?;
            (session_id, agent, false)
        }
        ReviewerChoice::New {
            agent,
            model,
            reasoning_effort,
        } => {
            let reviewer = create_reviewer(
                state,
                client,
                &stored,
                &launch,
                agent,
                model,
                reasoning_effort,
            )
            .await?;
            (reviewer, agent, true)
        }
    };
    let now = now_unix_ms();
    let review = Review {
        review_id: ReviewId::new(),
        implementer_session_id: stored.session_id.clone(),
        implementer_agent: stored.agent,
        reviewer_session_id: reviewer.clone(),
        reviewer_agent,
        workspace_path: launch.as_str().to_owned(),
        created_at_unix_ms: now,
        rounds: vec![ReviewRound {
            round: 1,
            status: ReviewStatus::Requested,
            brief: crate::tool_text::head(&brief, BRIEF_KEPT).text,
            evidence,
            requested_at_unix_ms: now,
            request_turn_id: None,
            finished_at_unix_ms: None,
            detail: None,
            returned_turn_id: None,
            returned_at_unix_ms: None,
            returned_stale: false,
        }],
    };
    if let Err(error) = state.reviews.insert(review.clone()) {
        if created {
            crate::close_live_session(state, &reviewer).await;
        }
        return Err((INTERNAL, format!("Could not record the review: {error}")));
    }
    notify(state, &review).await;
    let prompt = format!("{brief}\n\n{evidence_text}");
    send_round(state, &review.review_id, 1, &reviewer, prompt, created).await
}

/// A new conversation on `agent` in the implementer's workspace, titled for
/// the review.
async fn create_reviewer(
    state: &Arc<ServerState>,
    client: &RpcClient,
    implementer: &StoredSessionIdentity,
    launch: &AgentPath,
    agent: AgentKind,
    model: Option<String>,
    reasoning_effort: Option<String>,
) -> Result<SessionId, (i32, String)> {
    let created = crate::create_session(
        state,
        client,
        CreateSessionParams {
            workspace_path: Some(implementer.workspace_path.clone()),
            agent,
            model: model.filter(|model| !model.trim().is_empty()),
            reasoning_effort: reasoning_effort.filter(|effort| !effort.trim().is_empty()),
            transport: Some(crate::session::primary_transport(agent)),
            permission_mode: None,
            team: None,
            web_search: None,
            plugin_dir: None,
            start_choices: None,
            tool_restrictions: None,
            append_system_prompt: None,
            codex_project_trust: None,
            project_id: None,
            section_id: None,
            projectless: false,
        },
        (launch != &implementer.workspace_path).then(|| launch.clone()),
    )
    .await
    .map_err(|(code, message)| {
        (
            code,
            format!(
                "Could not start a {} reviewer: {message}",
                agent_name(agent)
            ),
        )
    })?;
    let reviewer = created.snapshot.session_id;
    let title = reviewer_title(implementer.title());
    if let Err(error) =
        state
            .durable_store
            .lock()
            .await
            .update_session(&reviewer, Some(title), None, None)
    {
        eprintln!("agentd: could not title a reviewer's conversation: {error}");
    }
    Ok(reviewer)
}

fn reviewer_title(implementer: &str) -> String {
    let name = implementer.lines().next().unwrap_or_default().trim();
    let title = if name.is_empty() {
        "Review".to_owned()
    } else {
        format!("Review: {name}")
    };
    if title.chars().count() > TITLE_CHARS {
        format!(
            "{}…",
            title.chars().take(TITLE_CHARS - 1).collect::<String>()
        )
    } else {
        title
    }
}

/// Send a recorded round to its reviewer and follow it; the review as it
/// stands after, or why the request could not be sent.
async fn send_round(
    state: &Arc<ServerState>,
    review: &ReviewId,
    round: u32,
    reviewer: &SessionId,
    prompt: String,
    created: bool,
) -> Answer {
    match crate::start_turn_now(
        state,
        reviewer,
        prompt,
        Vec::new(),
        None,
        crate::TurnSource::Forwarded(None),
    )
    .await
    {
        Ok(turn) => {
            let stopped_meanwhile = state
                .reviews
                .update(review, |review| {
                    let Some(entry) = round_mut(review, round) else {
                        return true;
                    };
                    entry.request_turn_id = Some(turn.clone());
                    let stopped = entry.status != ReviewStatus::Requested;
                    if !stopped {
                        entry.status = ReviewStatus::Reviewing;
                    }
                    stopped
                })
                .ok()
                .flatten();
            let Some((updated, stopped)) = stopped_meanwhile else {
                return Err((INTERNAL, "The review was not recorded.".to_owned()));
            };
            if stopped && let Some(session) = live(state, reviewer).await {
                let _ = session.cancel_turn(&turn).await;
            }
            notify(state, &updated).await;
            tokio::spawn(watch_round(
                Arc::downgrade(state),
                review.clone(),
                round,
                reviewer.clone(),
                turn,
            ));
            to_value(ReviewResponse { review: updated })
        }
        Err(refusal) => {
            let failed = state
                .reviews
                .update(review, |review| {
                    if let Some(entry) = round_mut(review, round) {
                        entry.status = ReviewStatus::Failed;
                        entry.detail = Some(refusal.message.clone());
                        entry.finished_at_unix_ms = Some(now_unix_ms());
                    }
                })
                .ok()
                .flatten();
            if created {
                crate::close_live_session(state, reviewer).await;
            }
            if let Some((failed, ())) = failed {
                notify(state, &failed).await;
            }
            Err((
                refusal.code,
                format!("The review request could not be sent: {}", refusal.message),
            ))
        }
    }
}

fn round_mut(review: &mut Review, round: u32) -> Option<&mut ReviewRound> {
    review.rounds.iter_mut().find(|entry| entry.round == round)
}

/// Follow a round's reviewer turn until it ends, then record how and tell
/// the desktop.
async fn watch_round(
    state: Weak<ServerState>,
    review: ReviewId,
    round: u32,
    reviewer: SessionId,
    turn: TurnId,
) {
    loop {
        tokio::time::sleep(WATCH_INTERVAL).await;
        let Some(state) = state.upgrade() else {
            return;
        };
        // Stopped, or settled some other way: nothing more to follow.
        let active = state.reviews.get(&review).is_some_and(|current| {
            current
                .rounds
                .iter()
                .any(|entry| entry.round == round && entry.status.is_active())
        });
        if !active {
            return;
        }
        let outcome = match live(&state, &reviewer).await {
            // No longer live: its journal says how the turn ended, if it did.
            None => {
                let root = state.durable_store.lock().await.root().to_path_buf();
                Some(record::ended_offline(
                    &root,
                    &reviewer,
                    &turn,
                    (
                        ReviewStatus::Stopped,
                        Some(
                            "The reviewer's conversation was closed before it finished.".to_owned(),
                        ),
                    ),
                ))
            }
            Some(session) => {
                let snapshot = session.snapshot().await;
                let status = snapshot
                    .turns
                    .iter()
                    .find(|entry| entry.turn_id == turn)
                    .map(|entry| entry.status.clone());
                match status {
                    Some(TurnStatus::Completed | TurnStatus::Failed | TurnStatus::Cancelled) => {
                        let root = state.durable_store.lock().await.root().to_path_buf();
                        Some(record::ended_offline(
                            &root,
                            &reviewer,
                            &turn,
                            match status {
                                Some(TurnStatus::Completed) => (ReviewStatus::FindingsReady, None),
                                Some(TurnStatus::Failed) => (ReviewStatus::Failed, None),
                                _ => (ReviewStatus::Stopped, None),
                            },
                        ))
                    }
                    _ if snapshot.runtime == SessionRuntimeState::Exited => Some((
                        ReviewStatus::Failed,
                        Some("The reviewer's Agent process exited.".to_owned()),
                    )),
                    _ => None,
                }
            }
        };
        let Some((status, detail)) = outcome else {
            continue;
        };
        let settled = state
            .reviews
            .update(&review, |current| {
                if let Some(entry) = round_mut(current, round)
                    && entry.status.is_active()
                {
                    entry.status = status;
                    entry.detail = detail;
                    entry.finished_at_unix_ms = Some(now_unix_ms());
                }
            })
            .ok()
            .flatten();
        if let Some((settled, ())) = settled {
            notify(&state, &settled).await;
        }
        return;
    }
}

/// Stop the latest round while the reviewer works on it.
async fn stop(state: &Arc<ServerState>, params: Value) -> Answer {
    let params: StopReviewParams = parse(params)?;
    let current = state
        .reviews
        .get(&params.review_id)
        .ok_or((NOT_FOUND, "The review was not found.".to_owned()))?;
    let Some(round) = current
        .rounds
        .last()
        .filter(|round| round.status.is_active())
    else {
        return to_value(ReviewResponse { review: current });
    };
    if let (Some(turn), Some(session)) = (
        round.request_turn_id.as_ref(),
        live(state, &current.reviewer_session_id).await,
    ) {
        let _ = session.cancel_turn(turn).await;
    }
    let number = round.round;
    let stopped = state
        .reviews
        .update(&params.review_id, |review| {
            if let Some(entry) = round_mut(review, number)
                && entry.status.is_active()
            {
                entry.status = ReviewStatus::Stopped;
                entry.detail = Some("Stopped before the reviewer finished.".to_owned());
                entry.finished_at_unix_ms = Some(now_unix_ms());
            }
        })
        .map_err(|error| (INTERNAL, format!("Could not record the stop: {error}")))?
        .map(|(review, ())| review)
        .unwrap_or(current);
    notify(state, &stopped).await;
    to_value(ReviewResponse { review: stopped })
}

/// A round's findings: the reviewer's final reply to it, read from its
/// conversation's journal without opening it for writing.
async fn read_findings(state: &Arc<ServerState>, params: Value) -> Answer {
    let params: ReadReviewFindingsParams = parse(params)?;
    let review = state
        .reviews
        .get(&params.review_id)
        .ok_or((NOT_FOUND, "The review was not found.".to_owned()))?;
    let round = match params.round {
        Some(number) => review.rounds.iter().find(|round| round.round == number),
        None => review.rounds.last(),
    }
    .ok_or((NOT_FOUND, "The round was not found.".to_owned()))?;
    let Some(turn) = round.request_turn_id.clone() else {
        return to_value(ReviewFindings {
            round: round.round,
            findings: None,
        });
    };
    let root = state.durable_store.lock().await.root().to_path_buf();
    let reviewer = review.reviewer_session_id.clone();
    let text = tokio::task::spawn_blocking(move || reply_text(&root, &reviewer, &turn))
        .await
        .unwrap_or_default();
    let text = text.trim();
    to_value(ReviewFindings {
        round: round.round,
        findings: (!text.is_empty())
            .then(|| crate::tool_text::head_and_tail(text, FINDINGS_LIMIT).text),
    })
}

/// Give a finished round's findings back to the implementer's conversation:
/// a turn Synchord begins there, whose message is the findings with the
/// revision they apply to. The desktop starts the implementer's Agent first; a round is returned once.
async fn return_findings(state: &Arc<ServerState>, params: Value) -> Answer {
    let params: ReturnReviewParams = parse(params)?;
    let note = params
        .note
        .as_deref()
        .map(str::trim)
        .filter(|note| !note.is_empty());
    if note.is_some_and(|note| note.chars().count() > MAX_REVIEW_NOTE_CHARS) {
        return Err((
            INVALID_PARAMS,
            "The note is longer than 4,000 characters.".to_owned(),
        ));
    }
    let Some(_returning) = state.reviews.claim_return(&params.review_id) else {
        return Err((
            BUSY,
            "These findings are already on their way back.".to_owned(),
        ));
    };
    let review = state
        .reviews
        .get(&params.review_id)
        .ok_or((NOT_FOUND, "The review was not found.".to_owned()))?;
    let round = match params.round {
        Some(number) => review.rounds.iter().find(|round| round.round == number),
        None => review.rounds.last(),
    }
    .cloned()
    .ok_or((NOT_FOUND, "The round was not found.".to_owned()))?;
    match round.status {
        ReviewStatus::FindingsReady => {}
        ReviewStatus::Returned => {
            return Err((
                INVALID_PARAMS,
                "These findings were already returned.".to_owned(),
            ));
        }
        _ => {
            return Err((
                INVALID_PARAMS,
                "The reviewer has not finished this round.".to_owned(),
            ));
        }
    }
    let implementer = review.implementer_session_id.clone();
    let reviewer_title = {
        let store = state.durable_store.lock().await;
        if !store.contains_session(&implementer) {
            return Err((
                NOT_FOUND,
                "The implementer's conversation was deleted.".to_owned(),
            ));
        }
        store
            .session(&review.reviewer_session_id)
            .map(|stored| stored.title().trim().to_owned())
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| "Review".to_owned())
    };
    if live(state, &implementer).await.is_none() {
        return Err((
            NOT_LIVE,
            "The implementer's conversation is not running; open it first.".to_owned(),
        ));
    }
    if running(state, &implementer).await {
        return Err((
            BUSY,
            "Wait for the implementer's turn to finish before returning the findings.".to_owned(),
        ));
    }
    let Some(turn) = round.request_turn_id.clone() else {
        return Err((INVALID_PARAMS, "The round has no reviewer turn.".to_owned()));
    };
    let root = state.durable_store.lock().await.root().to_path_buf();
    let reviewer = review.reviewer_session_id.clone();
    let reply = tokio::task::spawn_blocking(move || reply_text(&root, &reviewer, &turn))
        .await
        .unwrap_or_default();
    let reply = reply.trim();
    if reply.is_empty() {
        return Err((
            INVALID_PARAMS,
            "The reviewer gave no findings to return.".to_owned(),
        ));
    }
    // Findings apply to the revision they were given: a workspace that has
    // left it gets them only when the user says so, and they say it.
    let (_, launch) = implementer_of(state, &implementer).await?;
    let staleness = staleness(&launch, &round).await;
    let stale = (staleness.freshness == ReviewFreshness::Stale).then(|| findings::Stale {
        files: staleness
            .changed
            .iter()
            .take(STALE_NAMED)
            .map(|file| file.path.clone())
            .collect(),
        more: (staleness.changed.len().saturating_sub(STALE_NAMED)) as u32
            + staleness.changed_omitted,
    });
    if let Some(stale) = &stale
        && !params.acknowledge_stale
    {
        return Err((REVIEW_STALE, stale_refusal(stale)));
    }
    let prompt = findings::compose(&findings::Returned {
        round: round.round,
        reviewer_agent: agent_name(review.reviewer_agent),
        reviewer_title: &reviewer_title,
        revision: &round.evidence.revision,
        brief: &round.brief,
        note,
        findings: &crate::tool_text::head_and_tail(reply, FINDINGS_LIMIT).text,
        stale: stale.as_ref(),
    });
    let origin = TurnOrigin::Review {
        review_id: Some(review.review_id.clone()),
        round: round.round,
        reviewer: Some(review.reviewer_agent),
    };
    let turn = crate::start_turn_now(
        state,
        &implementer,
        prompt,
        Vec::new(),
        None,
        crate::TurnSource::Forwarded(Some(origin)),
    )
    .await
    .map_err(|refusal| {
        (
            refusal.code,
            format!("The findings could not be returned: {}", refusal.message),
        )
    })?;
    let returned = state
        .reviews
        .update(&review.review_id, |current| {
            if let Some(entry) = round_mut(current, round.round) {
                entry.status = ReviewStatus::Returned;
                entry.returned_turn_id = Some(turn.clone());
                entry.returned_at_unix_ms = Some(now_unix_ms());
                entry.returned_stale = stale.is_some();
            }
        })
        .map_err(|error| (INTERNAL, format!("Could not record the return: {error}")))?
        .map(|(review, ())| review)
        .ok_or((NOT_FOUND, "The review was not found.".to_owned()))?;
    notify(state, &returned).await;
    to_value(ReviewResponse { review: returned })
}

/// A conversation's record and where its Agent works, by its id.
async fn implementer_of(
    state: &Arc<ServerState>,
    session: &SessionId,
) -> Result<(StoredSessionIdentity, AgentPath), (i32, String)> {
    implementer(state, session).await.map_err(|(code, _)| {
        (
            code,
            "The implementer's conversation was deleted.".to_owned(),
        )
    })
}

/// A round's revision against the implementer's workspace now.
async fn staleness(launch: &AgentPath, round: &ReviewRound) -> ReviewStaleness {
    let reviewed = &round.evidence.revision;
    let unknown = |current, note: &str| ReviewStaleness {
        round: round.round,
        freshness: ReviewFreshness::Unknown,
        current,
        changed: Vec::new(),
        changed_omitted: 0,
        note: Some(note.to_owned()),
    };
    let Some(reviewed_tree) = &reviewed.workspace_tree else {
        return unknown(
            synchord_protocol::ReviewRevision::default(),
            "The round recorded no Git revision, so Synchord cannot tell whether the work changed.",
        );
    };
    let now =
        evidence::workspace_state(Path::new(launch.as_str()), reviewed.tree.as_deref(), false)
            .await;
    let Some(current_tree) = now.revision.workspace_tree.clone() else {
        return unknown(
            now.revision,
            now.problem
                .as_deref()
                .unwrap_or("Synchord could not take the workspace's revision now."),
        );
    };
    if &current_tree == reviewed_tree {
        return ReviewStaleness {
            round: round.round,
            freshness: ReviewFreshness::Current,
            current: now.revision,
            changed: Vec::new(),
            changed_omitted: 0,
            note: None,
        };
    }
    // The files that differ, when Git still has the reviewed tree.
    let (changed, note) = if now.since.is_some() {
        (now.files, None)
    } else {
        (
            Vec::new(),
            Some("Git no longer has the reviewed revision, so the files that differ cannot be listed.".to_owned()),
        )
    };
    let listed = changed.len().min(evidence::FILES_LISTED);
    ReviewStaleness {
        round: round.round,
        freshness: ReviewFreshness::Stale,
        current: now.revision,
        changed_omitted: (changed.len() - listed) as u32,
        changed: changed.into_iter().take(listed).collect(),
        note,
    }
}

fn stale_refusal(stale: &findings::Stale) -> String {
    let files = if stale.files.is_empty() {
        String::new()
    } else {
        format!(
            " ({}{})",
            stale.files.join(", "),
            if stale.more > 0 {
                format!(" and {} more", stale.more)
            } else {
                String::new()
            }
        )
    };
    format!(
        "The work has changed since this review{files}, so its findings may not apply. Ask the reviewer for another round, or return the findings marked as stale."
    )
}

/// Whether the latest round's revision is still the implementer's work.
async fn freshness(state: &Arc<ServerState>, params: Value) -> Answer {
    let params: ReadReviewFreshnessParams = parse(params)?;
    let review = state
        .reviews
        .get(&params.review_id)
        .ok_or((NOT_FOUND, "The review was not found.".to_owned()))?;
    let round = review
        .rounds
        .last()
        .cloned()
        .ok_or((NOT_FOUND, "The review has no round.".to_owned()))?;
    let (_, launch) = implementer_of(state, &review.implementer_session_id).await?;
    to_value(staleness(&launch, &round).await)
}

/// Ask the same reviewer for another round once the implementer revised:
/// the evidence runs from the revision the last reviewed round saw, with
/// the turns and checks since.
async fn next_round(state: &Arc<ServerState>, params: Value) -> Answer {
    let params: NextReviewRoundParams = parse(params)?;
    let brief = params.brief.trim().to_owned();
    if let Some(problem) = brief_problem(&brief) {
        return Err((INVALID_PARAMS, problem.to_owned()));
    }
    let review = state
        .reviews
        .get(&params.review_id)
        .ok_or((NOT_FOUND, "The review was not found.".to_owned()))?;
    if let Some(working) = review.rounds.iter().find(|round| round.status.is_active()) {
        return Err((
            BUSY,
            format!("The reviewer is still working on round {}.", working.round),
        ));
    }
    let (stored, launch) = implementer_of(state, &review.implementer_session_id).await?;
    if running(state, &stored.session_id).await {
        return Err((
            BUSY,
            "Wait for the implementer's turn to finish before asking for another round.".to_owned(),
        ));
    }
    let reviewer = review.reviewer_session_id.clone();
    if !state.durable_store.lock().await.contains_session(&reviewer) {
        return Err((
            NOT_FOUND,
            "The reviewer's conversation was deleted.".to_owned(),
        ));
    }
    if live(state, &reviewer).await.is_none() {
        return Err((
            NOT_LIVE,
            "The reviewer's conversation is not running; open it first.".to_owned(),
        ));
    }
    let (evidence, evidence_text) = capture(state, &stored, &launch, Some(&review)).await;
    if let Some(expected) = &params.expected_workspace_tree
        && evidence.revision.workspace_tree.as_ref() != Some(expected)
    {
        return Err((
            PREPARED_EVIDENCE_STALE,
            "The workspace changed since its evidence was shown. Look at it again before sending."
                .to_owned(),
        ));
    }
    let number = review.rounds.last().map_or(1, |round| round.round + 1);
    let now = now_unix_ms();
    let added = state
        .reviews
        .update(&review.review_id, |current| {
            // Another round may have begun meanwhile.
            if current.rounds.iter().any(|round| round.status.is_active()) {
                return false;
            }
            current.rounds.push(ReviewRound {
                round: number,
                status: ReviewStatus::Requested,
                brief: crate::tool_text::head(&brief, BRIEF_KEPT).text,
                evidence,
                requested_at_unix_ms: now,
                request_turn_id: None,
                finished_at_unix_ms: None,
                detail: None,
                returned_turn_id: None,
                returned_at_unix_ms: None,
                returned_stale: false,
            });
            true
        })
        .map_err(|error| (INTERNAL, format!("Could not record the round: {error}")))?;
    let Some((added, true)) = added else {
        return Err((BUSY, "Another round of this review has begun.".to_owned()));
    };
    notify(state, &added).await;
    let prompt = format!("{brief}\n\n{evidence_text}");
    send_round(state, &review.review_id, number, &reviewer, prompt, false).await
}

/// A turn's final reply text, as the journal holds it.
pub(crate) fn reply_text(root: &Path, session: &SessionId, turn: &TurnId) -> String {
    let mut text = String::new();
    for event in crate::event_journal::read_turn(root, session, turn) {
        match event.event {
            synchord_protocol::SessionEventKind::AgentMessageChunk { text: chunk } => {
                text.push_str(&chunk);
            }
            synchord_protocol::SessionEventKind::AgentMessageSnapshot { text: whole } => {
                text = whole;
            }
            _ => {}
        }
    }
    text
}

async fn notify(state: &ServerState, review: &Review) {
    let _ = state
        .desktop
        .notify(
            "review.changed",
            serde_json::to_value(ReviewChangedNotification {
                review: review.clone(),
            })
            .expect("reviews serialize"),
        )
        .await;
}

fn agent_name(agent: AgentKind) -> &'static str {
    crate::agent_registry::launch_for(agent).name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_brief_is_words_of_a_bounded_length() {
        assert!(brief_problem("").is_some());
        assert!(brief_problem("/review this").is_none());
        assert!(brief_problem(&"x".repeat(MAX_REVIEW_BRIEF_CHARS + 1)).is_some());
        assert!(brief_problem("Check the parser for off-by-one errors.").is_none());
    }

    #[test]
    fn a_reviewer_is_titled_after_the_work_on_one_bounded_line() {
        assert_eq!(reviewer_title("Parser fix\nmore"), "Review: Parser fix");
        assert_eq!(reviewer_title("  "), "Review");
        let long = reviewer_title(&"y".repeat(200));
        assert_eq!(long.chars().count(), TITLE_CHARS);
        assert!(long.ends_with('…'));
    }
}
