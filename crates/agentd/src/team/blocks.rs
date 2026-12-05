//! Leads without Synchord's team tool. While delegation is on, the
//! user's message carries a team note the lead has not seen yet; the lead
//! delegates in a fenced `hydra` block in its reply; and when the heads that
//! block started have finished, their reports come back as a turn Synchord
//! begins in the lead.
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Weak};
use std::time::Duration;

use serde_json::Value;
use synchord_protocol::{
    AgentKind, SessionId, SessionRuntimeState, TeamLeadRoute, TeamSettings, TurnId, TurnOrigin,
    TurnStatus, member_names,
};

use super::catalog;
use super::heads::{self, status_word};
use super::record::Record;
use super::stream::{self, Reply};
use super::{agent_id, agent_name};
use crate::ServerState;
use crate::event_tap::Tap;

const WATCH_INTERVAL: Duration = Duration::from_millis(200);
/// How often a lead that writes nothing is looked at: gone, or its Agent
/// exited, its turn will not end.
const LOOK_INTERVAL: Duration = Duration::from_secs(1);
/// Heads one reply may start; entries past it are reported, not started.
const MAX_BLOCK_ENTRIES: usize = 16;
/// A head's report as the lead receives it, head and tail.
const REPORT_LIMIT: usize = 24 * 1024;

/// What a block lead is told, after a `---` line under the user's message,
/// the first time and whenever the team's settings change.
pub(super) fn note(settings: &TeamSettings) -> String {
    let example = member_names(&settings.members, agent_id)
        .into_iter()
        .next()
        .unwrap_or_else(|| "codex-1".to_owned());
    format!(
        "Synchord team: {policy}\n\nTo start heads, end your reply with a fenced block whose info string is hydra, holding a JSON array of {{\"member\", \"title\", \"brief\"}}, and stop there:\n\n```hydra\n[{{\"member\": \"{example}\", \"title\": \"Short title\", \"brief\": \"The complete task: the goal, the files it may change, constraints, how to check its work and what to report.\"}}]\n```\n\nInside a brief, write code in words or in single backticks: three backticks would end the block. {members} {workspace} When they finish, their reports come back to you as your next message: build on them rather than redoing them. A request that is yours alone ends with no block.",
        policy = super::DELEGATE_FIRST,
        members = members_sentence(settings),
        workspace = workspace_sentence(settings),
    )
}

/// The members a lead may give work to, each on the model, effort and
/// permission mode the user set for it, so the lead can route by them.
fn members_sentence(settings: &TeamSettings) -> String {
    format!(
        "Your members: {}. Each takes one part at a time, all may work at once, and each part has {} minutes; give each the part that fits its model, effort and permissions.",
        catalog::members_described(&settings.members),
        settings.minutes_per_head,
    )
}

fn workspace_sentence(settings: &TeamSettings) -> &'static str {
    if settings.worktrees {
        "Each head works in its own Git worktree of this checkout; when it finishes, its changes are merged back into your checkout, and its report lists them and any conflicts."
    } else {
        "Heads share this checkout, so give each different files."
    }
}

/// With every other message of the user's while the team is on: a lead that
/// was told the whole note once hears that it still holds. Droppy Code sends
/// its whole policy with every message; the note is long, so this is its
/// reminder.
const REMINDER: &str = "Synchord team: still on, as the team note above says. Delegate first: anything bigger than one obvious change to one file goes to heads, reading included, in a hydra block at the end of your reply.";

/// What a block lead that was told how to delegate is told once delegation
/// is switched off.
const OFF_NOTE: &str = "Synchord team: delegation is off now. Do not start heads; a hydra block in your reply starts nothing.";

/// What Codex is told with a turn while it leads with the tool: in the turn's
/// developer context, which the transcript never shows.
fn codex_context(settings: &TeamSettings) -> String {
    format!(
        "{policy}\n\n{members} {workspace}",
        policy = super::tool_lead_policy(),
        members = members_sentence(settings),
        workspace = workspace_sentence(settings),
    )
}

const CODEX_REMINDER: &str = "Synchord team: still on, as the team instructions above say. Delegate first: anything bigger than one obvious change to one file goes to heads through `synchord_team`, reading included.";

/// A conversation's team record, its route, and its Agent, if it leads.
async fn lead(
    state: &ServerState,
    session: &SessionId,
) -> Option<(Record, TeamLeadRoute, AgentKind)> {
    let record = state.teams.record(session)?;
    let (agent, native) = state
        .durable_store
        .lock()
        .await
        .session(session)
        .map(|stored| (stored.agent, stored.native_session_id.clone()))?;
    let route = heads::route(agent, record.tool_thread.as_deref(), &native);
    Some((record, route, agent))
}

/// A conversation's team record, if it leads by block, on or off.
async fn block_lead(state: &ServerState, session: &SessionId) -> Option<Record> {
    lead(state, session)
        .await
        .and_then(|(record, route, _)| (route == TeamLeadRoute::Block).then_some(record))
}

/// What a lead is told with a message of the user's, and the settings that
/// tells it, to remember once the turn began.
pub(crate) struct Briefing {
    /// The user's words, with a block lead's note after them.
    pub(crate) prompt: String,
    /// For Codex leading with the tool: the turn's developer context.
    pub(crate) context: Option<String>,
    pub(crate) told: Option<TeamSettings>,
}

/// The prompt a lead's message is sent with. A block lead gets its team note
/// when it has not been told these settings, a reminder while it has, and a
/// note when delegation went off since it was told; Codex with the tool gets
/// the same in a developer context; Claude Code's is in its system prompt.
/// `plain` is a message the user wrote, not a command, a skill or a turn of
/// Synchord's.
pub(crate) async fn brief_lead(
    state: &ServerState,
    session: &SessionId,
    prompt: String,
    plain: bool,
) -> Briefing {
    let unchanged = |prompt| Briefing {
        prompt,
        context: None,
        told: None,
    };
    if !plain {
        return unchanged(prompt);
    }
    let Some((record, route, agent)) = lead(state, session).await else {
        return unchanged(prompt);
    };
    let told = record.briefed.as_ref();
    let fresh = told != Some(&record.settings);
    match route {
        TeamLeadRoute::Block => {
            let note = if record.settings.enabled {
                Some(if fresh {
                    note(&record.settings)
                } else {
                    REMINDER.to_owned()
                })
            } else {
                told.is_some_and(|told| told.enabled)
                    .then(|| OFF_NOTE.to_owned())
            };
            match note {
                Some(note) => Briefing {
                    prompt: format!("{prompt}\n\n---\n{note}"),
                    context: None,
                    told: Some(record.settings),
                },
                None => unchanged(prompt),
            }
        }
        TeamLeadRoute::Tool if agent == AgentKind::Codex && record.settings.enabled => Briefing {
            prompt,
            context: Some(if fresh {
                codex_context(&record.settings)
            } else {
                CODEX_REMINDER.to_owned()
            }),
            told: Some(record.settings),
        },
        TeamLeadRoute::Tool => unchanged(prompt),
    }
}

/// A lead's turn began: remember what its note told it, and follow a block
/// lead's turn for the heads its reply asks for.
pub(crate) async fn block_turn_started(
    state: &Arc<ServerState>,
    session: &SessionId,
    turn: &TurnId,
    told: Option<TeamSettings>,
) {
    if let Some(settings) = told
        && let Err(error) = state
            .teams
            .update(session, |record| record.briefed = Some(settings))
    {
        eprintln!("agentd: could not record the team note: {error}");
    }
    if block_lead(state, session)
        .await
        .is_some_and(|record| record.settings.enabled)
    {
        // Listening before the journal is read: no event falls between.
        let tap = crate::event_tap::tap(session);
        tokio::spawn(follow_turn(
            Arc::downgrade(state),
            session.clone(),
            turn.clone(),
            tap,
        ));
    }
}

/// Follow a block lead's turn as its reply streams: each entry of a hydra
/// block starts its member once the lead has written it whole. When the turn
/// completes, what is left of the reply starts too; a turn stopped or failed
/// starts nothing more, and its members already at work stay. Their reports
/// come back when they have all finished.
///
/// Boxed: its heads' turns, and the reports turn, begin through the same
/// hook that spawns this, and a named future type breaks that cycle.
fn follow_turn(
    state: Weak<ServerState>,
    lead: SessionId,
    turn: TurnId,
    tap: Tap,
) -> Pin<Box<dyn Future<Output = ()> + Send>> {
    Box::pin(follow(state, lead, turn, tap))
}

async fn follow(state: Weak<ServerState>, lead: SessionId, turn: TurnId, mut tap: Tap) {
    let mut reply = Reply::default();
    let mut ended = None;
    {
        let Some(state) = state.upgrade() else {
            return;
        };
        let root = state.durable_store.lock().await.root().to_path_buf();
        for event in crate::event_journal::read_turn(&root, &lead, &turn) {
            ended = reply.take(&event, &turn).or(ended);
        }
    }
    let mut starts = Starts::default();
    let mut read = None;
    let status = loop {
        if let Some(status) = ended.take() {
            break status;
        }
        if read != Some(reply.revision) {
            read = Some(reply.revision);
            let Some(state) = state.upgrade() else {
                return;
            };
            starts
                .advance(&state, &lead, &turn, &reply.text, false)
                .await;
        }
        tokio::select! {
            event = tap.recv() => {
                let Some(event) = event else {
                    return;
                };
                ended = reply.take(&event, &turn);
                // Everything already emitted, before the reply is read again.
                while ended.is_none()
                    && let Some(event) = tap.try_recv()
                {
                    ended = reply.take(&event, &turn);
                }
            }
            () = tokio::time::sleep(LOOK_INTERVAL) => {
                let Some(state) = state.upgrade() else {
                    return;
                };
                let Some(session) = state.sessions.lock().await.get(&lead).cloned() else {
                    return;
                };
                if session.snapshot().await.runtime == SessionRuntimeState::Exited {
                    return;
                }
            }
        }
    };
    drop(tap);
    let Some(state) = state.upgrade() else {
        return;
    };
    if status == TurnStatus::Completed {
        starts
            .advance(&state, &lead, &turn, &reply.text, true)
            .await;
    } else if starts.started.is_empty() {
        // Stopped or failed before any member started: nothing to report.
        return;
    }
    if starts.started.is_empty() && starts.refused.is_empty() {
        return;
    }
    tokio::spawn(report_when_done(
        Arc::downgrade(&state),
        lead,
        starts.started,
        starts.refused,
    ));
}

/// What a lead's reply has started, and refused, so far.
#[derive(Default)]
struct Starts {
    /// The entries already taken, by their place in the reply.
    taken: usize,
    started: Vec<String>,
    refused: Vec<String>,
}

impl Starts {
    /// Start the entries the reply has completed since it was last read.
    async fn advance(
        &mut self,
        state: &Arc<ServerState>,
        lead: &SessionId,
        turn: &TurnId,
        reply: &str,
        ended: bool,
    ) {
        let entries = stream::entries(reply, ended);
        for (index, entry) in entries.into_iter().enumerate().skip(self.taken) {
            self.taken = index + 1;
            let arguments = match entry {
                Ok(arguments) if index < MAX_BLOCK_ENTRIES => arguments,
                Ok(arguments) => {
                    self.refused.push(format!(
                        "{}: only {MAX_BLOCK_ENTRIES} heads can be asked for in one reply.",
                        describe(&arguments)
                    ));
                    continue;
                }
                Err(reason) => {
                    self.refused.push(reason);
                    continue;
                }
            };
            match heads::start_head(state, &state.desktop, lead, &arguments, Some(turn)).await {
                Ok(head) => self.started.push(head.handle),
                Err(reason) => self
                    .refused
                    .push(format!("{}: {reason}", describe(&arguments))),
            }
        }
    }
}

/// Once every head the reply started has finished and the lead is idle,
/// begin a turn in the lead with their reports, after any message of the
/// user's that is on its way or queued. A lead that closes first keeps them
/// in its team panel. Boxed for the same reason as `follow_turn`.
fn report_when_done(
    state: Weak<ServerState>,
    lead: SessionId,
    handles: Vec<String>,
    refused: Vec<String>,
) -> Pin<Box<dyn Future<Output = ()> + Send>> {
    Box::pin(report(state, lead, handles, refused))
}

async fn report(
    state: Weak<ServerState>,
    lead: SessionId,
    handles: Vec<String>,
    refused: Vec<String>,
) {
    loop {
        tokio::time::sleep(WATCH_INTERVAL).await;
        let Some(state) = state.upgrade() else {
            return;
        };
        let Some(record) = state.teams.record(&lead) else {
            return;
        };
        if handles.iter().any(|handle| {
            record
                .head(handle)
                .is_some_and(|head| head.status.is_active())
        }) {
            continue;
        }
        let Some(session) = state.sessions.lock().await.get(&lead).cloned() else {
            return;
        };
        let queued = state
            .durable_store
            .lock()
            .await
            .session(&lead)
            .is_some_and(|stored| stored.has_queued_prompts());
        if queued
            || crate::TurnStarting::count(&state, &lead) > 0
            || session
                .snapshot()
                .await
                .turns
                .iter()
                .any(|turn| turn.status == TurnStatus::Running)
        {
            continue;
        }
        let root = state.durable_store.lock().await.root().to_path_buf();
        let prompt = reports(&root, &record, &handles, &refused);
        let origin = TurnOrigin::Team {
            heads: handles.clone(),
        };
        match crate::start_turn_now(
            &state,
            &lead,
            prompt,
            Vec::new(),
            None,
            crate::TurnSource::Forwarded(Some(origin)),
        )
        .await
        {
            Ok(_) => {
                let _ = state.teams.update(&lead, |record| {
                    for head in &mut record.heads {
                        if handles.contains(&head.handle) {
                            head.collected = true;
                        }
                    }
                });
                heads::notify(&state, &state.desktop, &lead).await;
                return;
            }
            // Busy: a message of the user's went first, the lead began a
            // turn of its own first (a Codex goal's next step, Claude's reply
            // to a background task, a prompt Grok had queued), or another
            // conversation's turn runs in its workspace. The reports wait for
            // the next chance.
            Err(refusal)
                if refusal.code == crate::TURN_YIELDED
                    || refusal.code == -32021
                    || refusal.message.contains("already running") => {}
            Err(refusal) => {
                eprintln!(
                    "agentd: could not hand a lead its heads' reports: {}",
                    refusal.message
                );
                return;
            }
        }
    }
}

/// The message that hands a lead its heads' reports.
fn reports(root: &Path, record: &Record, handles: &[String], refused: &[String]) -> String {
    let mut text = String::from("Reports from your heads, sent by Synchord:\n");
    for handle in handles {
        let Some(head) = record.head(handle) else {
            continue;
        };
        let report = head
            .brief_turn_id
            .as_ref()
            .map(|turn| heads::reply_text(root, &head.session_id, turn, REPORT_LIMIT))
            .unwrap_or_default();
        text.push_str(&format!(
            "\n## {} · {} · {} — {}{}\n\n{}{}\n",
            head.handle,
            agent_name(head.agent),
            head.title,
            status_word(head.status),
            head.detail
                .as_ref()
                .map(|detail| format!(" ({detail})"))
                .unwrap_or_default(),
            heads::merge_summary(head)
                .map(|summary| format!("{summary}\n\n"))
                .unwrap_or_default(),
            if report.is_empty() {
                "(The head gave no final reply.)"
            } else {
                &report
            }
        ));
    }
    if !refused.is_empty() {
        text.push_str("\nNot started:\n");
        for reason in refused {
            text.push_str(&format!("- {reason}\n"));
        }
    }
    text.push_str("\nBuild on these reports rather than redoing them. If they open the next stage of the work, a head failed, or part of the request is still undone, send heads out again for exactly that with a new hydra block; never to verify or redo a head's work. Then answer the user.\n");
    text
}

/// An entry as the reports name it: its Agent and title.
fn describe(arguments: &Value) -> String {
    let agent = arguments["member"]
        .as_str()
        .or_else(|| {
            arguments["agent"]
                .as_str()
                .filter(|agent| !agent.is_empty())
        })
        .unwrap_or("?");
    match arguments["title"]
        .as_str()
        .filter(|title| !title.is_empty())
    {
        Some(title) => format!("{agent} \"{title}\""),
        None => agent.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use synchord_protocol::AgentKind;

    /// A finished reply's entries.
    fn parse(reply: &str) -> Vec<Result<Value, String>> {
        stream::entries(reply, true)
    }

    #[test]
    fn a_reply_names_its_heads_in_hydra_blocks_only() {
        let reply = "I will split this.\n\n```rust\nfn main() {}\n```\n\n```hydra\n[{\"agent\": \"Muse Code\", \"title\": \"Docs\", \"brief\": \"Write docs.\"},\n {\"agent\": \"codex\", \"task\": \"Parser\", \"prompt\": \"Fix it.\"}]\n```\nThen:\n```hydra\n{\"agent\": \"grok\", \"brief\": \"Review.\"}\n```";
        let entries = parse(reply)
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            entries,
            [
                json!({"action":"start","agent":"muse","title":"Docs","brief":"Write docs."}),
                json!({"action":"start","agent":"codex","title":"Parser","brief":"Fix it."}),
                json!({"action":"start","agent":"grok","brief":"Review."}),
            ]
        );
        assert!(parse("No block here.").is_empty());
        assert!(parse("```hydra\nnot json\n```")[0].is_err());
        // An unknown Agent is left for the start to refuse by name.
        assert_eq!(
            parse("```hydra\n[{\"agent\":\"copilot\",\"brief\":\"x\"}]\n```")[0]
                .as_ref()
                .unwrap()["agent"],
            "copilot"
        );
    }

    fn team(
        members: Vec<synchord_protocol::TeamMember>,
        minutes: u16,
        worktrees: bool,
    ) -> TeamSettings {
        TeamSettings {
            enabled: true,
            members,
            minutes_per_head: minutes,
            worktrees,
        }
    }

    fn member(
        agent: AgentKind,
        model: Option<&str>,
        effort: Option<&str>,
    ) -> synchord_protocol::TeamMember {
        synchord_protocol::TeamMember {
            agent,
            model: model.map(str::to_owned),
            reasoning_effort: effort.map(str::to_owned),
            permission_mode: None,
        }
    }

    /// A lead is told each member by name with what the user set for it, so
    /// two members of one Agent can take the parts that fit them.
    #[test]
    fn the_note_names_each_member_with_its_model_and_effort() {
        let note = note(&team(
            vec![
                member(AgentKind::Muse, Some("spark-1.3"), Some("high")),
                member(AgentKind::Muse, Some("spark-mini"), Some("low")),
                member(AgentKind::Codex, None, None),
            ],
            10,
            false,
        ));
        assert!(
            note.contains(
                "Your members: muse-1 (Muse Code; model spark-1.3, effort high), muse-2 (Muse Code; model spark-mini, effort low), codex-1 (Codex)."
            ),
            "{note}"
        );
        assert!(
            note.contains(
                "Each takes one part at a time, all may work at once, and each part has 10 minutes"
            ),
            "{note}"
        );
        assert!(
            note.contains("```hydra\n[{\"member\": \"muse-1\""),
            "{note}"
        );
        // A block names members; an Agent in place of one is read too.
        let entries: Vec<Value> = parse(
            "```hydra\n[{\"member\": \"muse-2\", \"brief\": \"Look.\"},\n {\"agent\": \"Codex\", \"brief\": \"Rewrite.\"}]\n```",
        )
        .into_iter()
        .map(Result::unwrap)
        .collect();
        assert_eq!(entries[0]["member"], "muse-2");
        assert_eq!(entries[1]["agent"], "codex");
        assert!(entries[1].get("member").is_none());
    }

    #[test]
    fn the_note_names_the_block_the_policy_and_the_workspace() {
        let note = note(&team(
            vec![
                member(AgentKind::Muse, None, None),
                member(AgentKind::Codex, None, None),
            ],
            20,
            false,
        ));
        assert!(
            note.contains("muse-1 (Muse Code), codex-1 (Codex)"),
            "{note}"
        );
        assert!(note.contains("each part has 20 minutes"));
        assert!(note.contains("Heads share this checkout"));
        // The policy: the switch is the request, delegate first.
        assert!(note.contains("Delegate first, work second"), "{note}");
        // The example in the note is a block its own parser reads.
        assert_eq!(parse(&note).len(), 1);
        assert!(parse(&note)[0].is_ok());
        // Heads in their own worktrees are described as such.
        let own = super::note(&team(vec![member(AgentKind::Codex, None, None)], 30, true));
        assert!(own.contains("its own Git worktree"), "{own}");
        assert!(own.contains("merged back into your checkout"), "{own}");
    }
}
