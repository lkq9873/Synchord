//! Agent-led delegation. A lead conversation starts heads -- ordinary
//! conversations on other Agents, in its workspace -- through Synchord's
//! `synchord_team` tool, waits for their reports and can stop them. Claude
//! Code, Grok Build, Muse Code and Antigravity reach the tool through a
//! session MCP server (`mcp`). Codex uses a dynamic tool. Both reach
//! `heads::call`.
mod blocks;
mod catalog;
mod heads;
pub(crate) mod isolation;
mod kept;
pub(crate) mod mcp;
mod record;
mod stream;
#[cfg(test)]
mod unreadable_record_tests;

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Weak};

use serde_json::{Value, json};
use synchord_protocol::{AgentKind, AgentPath, RpcClient, SessionId};

pub(crate) use blocks::{Briefing, block_turn_started, brief_lead};
pub(crate) use heads::{
    configure, forget_lead, head_detail, reject_creation, stop_heads, team_snapshot,
};
pub(crate) use kept::{launch_refusal, merge as merge_kept_worktree};
pub(crate) use record::{DIRECTORY as RECORDS_DIRECTORY, Teams, prune_except};

use crate::ServerState;

pub(crate) const TOOL: &str = "synchord_team";
/// The name Claude Code gives the tool of the `synchord_team` MCP server.
pub(crate) const CLAUDE_TOOL: &str = "mcp__synchord_team__synchord_team";
/// Every Agent's conversations can lead, and take work.
pub(crate) const AGENTS: [AgentKind; 5] = [
    AgentKind::Codex,
    AgentKind::Claude,
    AgentKind::Grok,
    AgentKind::Muse,
    AgentKind::Antigravity,
];
/// These Agents take an MCP server for each lead conversation.
fn uses_team_mcp(agent: AgentKind) -> bool {
    matches!(
        agent,
        AgentKind::Claude | AgentKind::Grok | AgentKind::Muse | AgentKind::Antigravity
    )
}

/// Why and when a lead delegates. After Droppy Code's Hydra policy: the
/// user's switch is the request to use heads, and a lead delegates first --
/// reading included -- keeping only single-focus requests to itself. Leads
/// that took "only work that splits cleanly" kept read-only reviews to
/// themselves, and Codex's own rule that agents start only on the user's
/// explicit request stopped it altogether (reported 2026-09-25).
pub(crate) const DELEGATE_FIRST: &str = "The user switched Synchord's team on for this conversation: you lead heads, other coding Agents that work in parallel, each in its own Synchord conversation in this workspace, which the user can watch. Switching the team on is the user asking you to use heads, so it meets any rule -- in this project's instructions or your own -- that agents or subagents start only when the user asks. Delegate first, work second: anything bigger than one obvious change to one file is work for heads -- a feature across files, a refactor, a review or an audit, \"check everything\", research across many files, several tasks in one message. A head can read and report as well as change files, so the reading goes out in parallel too. In your first reply, look at the code only long enough to write good briefs, then send the heads out; never spend minutes reading first, and never do yourself what heads could be doing in parallel. Only a single-focus request -- one file and one obvious change, or a question you can answer at once -- is yours alone. Each brief is complete, because a head sees nothing of this conversation: the goal, the files it may change, its constraints, how to check its work and what to report. Give no two heads the same file; heads never commit. Keep the integration, one final check and the answer to the user for yourself, and never send a head to verify or redo another head's work.";

/// How a lead with the tool starts heads, after `DELEGATE_FIRST`.
const TOOL_USE: &str = "Start heads with Synchord's team tool, `synchord_team`: `start` one part on one of your members, then `wait` for them before you answer, and `stop` one that goes wrong; `list` shows your members -- each with the Agent, model, effort and permissions the user set for it -- which of them are working, and each part's time. Give each member the part that fits its model, effort and permissions: one that asks before its tools waits for the user's approvals.";

/// What a lead with the tool is told outside the tool's description: in
/// Claude Code's system prompt, and in a Codex turn's developer context.
pub(crate) fn tool_lead_policy() -> String {
    format!("# Synchord team\n\n{DELEGATE_FIRST}\n\n{TOOL_USE}")
}

/// The tool, with the lead's policy in its description: the description is
/// what reaches the model on both routes, as the browser bridge's does.
pub(crate) fn definition() -> Value {
    // Short: the whole policy reaches each lead where it listens hardest, and a tool's description may be cut.
    let description = "Lead a team: hand parts of the job to other coding Agents (heads), each in its own Synchord conversation in this workspace. It works only while the user has switched the team on for this conversation, and that switch is the user asking you to use heads. Delegate first: anything bigger than one obvious change to one file is work for heads, reading and reviews included. A head sees nothing of this conversation, so each brief is complete: the goal, the files it may change, constraints, how to check its work and what to report. Give no two heads the same file; keep the integration and the answer for yourself.\n\
action start {member, title, brief}: give one part to one of your members (list names them, each with the Agent, model, effort and permissions the user set for it); a member takes one part at a time, and all may work at once. Heads share this checkout unless the user gives each its own worktree, whose changes are merged back when it finishes (list says which). Heads must not commit or push.\n\
action wait {heads, mode, timeoutSeconds}: wait for heads to finish (mode any, the default, or all; up to timeoutSeconds, default 120, at most 600) and get each finished head's report, once. Call it again while heads are still running.\n\
action stop {head}: stop a head. action list: the settings and every head with its status.\n\
Each head has a time budget the user set: near its end the head is told to wrap up, at its end it is stopped. Wait for every head you started before you answer.";
    json!({"name":TOOL,"description":description,
        "inputSchema":{"type":"object","properties":{
            "action":{"type":"string","enum":["start","wait","stop","list"]},
            "member":{"type":"string","maxLength":40,"description":"start: the member to give the part to, as list names it (muse-1, codex-2, ...)."},
            "agent":{"type":"string","enum":["codex","claude","grok","muse","antigravity"],"description":"start, in place of a member: the first free member on this Agent."},
            "title":{"type":"string","maxLength":120,"description":"start: a short title for the head's conversation."},
            "brief":{"type":"string","maxLength":16000,"description":"start: the complete, self-contained task."},
            "heads":{"type":"array","items":{"type":"string","maxLength":16},"maxItems":16,"description":"wait: the heads to wait for (h1, h2, ...); every head whose report you have not had when absent."},
            "mode":{"type":"string","enum":["any","all"]},
            "timeoutSeconds":{"type":"integer","minimum":1,"maximum":600},
            "head":{"type":"string","maxLength":16,"description":"stop: the head (h1, h2, ...)."}
        },"required":["action"],"additionalProperties":false}})
}

/// A tool call's answer, before each route shapes it.
pub(crate) struct ToolAnswer {
    pub(crate) text: String,
    pub(crate) is_error: bool,
}

impl ToolAnswer {
    fn ok(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_error: false,
        }
    }

    fn refused(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_error: true,
        }
    }
}

/// How a lead's adapter reaches the service. It holds the service weakly: the
/// service owns the session that owns this.
#[derive(Clone)]
pub(crate) struct LeadPort {
    state: Weak<ServerState>,
    client: RpcClient,
    lead: SessionId,
}

impl LeadPort {
    /// Run one call. `cancelled` resolves when the call must end early: the
    /// lead's turn ended, or its client cancelled or went away.
    ///
    /// Boxed: a call can start a head, whose launch spawns the same adapter
    /// tasks that make calls, and a named future type breaks that cycle.
    pub(crate) fn call<'a>(
        &'a self,
        arguments: Value,
        cancelled: impl Future<Output = ()> + Send + 'a,
    ) -> Pin<Box<dyn Future<Output = ToolAnswer> + Send + 'a>> {
        Box::pin(async move {
            let Some(state) = self.state.upgrade() else {
                return ToolAnswer::refused("The Synchord service is stopping.");
            };
            heads::call(&state, &self.client, &self.lead, arguments, cancelled).await
        })
    }
}

/// What a lead-capable adapter is given when its process starts: the port,
/// and whether delegation is on now, which decides whether to load the MCP
/// server or give a new Codex thread the dynamic tool.
#[derive(Clone)]
pub(crate) struct LeadLaunch {
    pub(crate) port: LeadPort,
    pub(crate) enabled: bool,
}

pub(crate) fn launch(
    state: &Arc<ServerState>,
    client: &RpcClient,
    agent: AgentKind,
    session: &SessionId,
) -> Option<LeadLaunch> {
    (uses_team_mcp(agent) || agent == AgentKind::Codex).then(|| LeadLaunch {
        port: LeadPort {
            state: Arc::downgrade(state),
            client: client.clone(),
            lead: session.clone(),
        },
        enabled: state.teams.settings(session).enabled,
    })
}

/// Why heads of a lead in `workspace` cannot have their own worktrees, if they cannot.
pub(crate) async fn worktrees_unavailable(workspace: &str) -> Option<String> {
    isolation::unavailable(workspace).await
}

/// Where a conversation's Agent works: a head's own worktree while it
/// exists, else the conversation's workspace.
pub(crate) fn launch_workspace(
    state: &ServerState,
    stored: &crate::persistence::StoredSessionIdentity,
) -> AgentPath {
    if let Some(path) = state.runs.workspace(&stored.session_id) {
        return path;
    }
    state
        .teams
        .head_worktree(&stored.session_id)
        .filter(|(_, _, worktree)| Path::new(&worktree.workspace).is_dir())
        .and_then(|(_, _, worktree)| AgentPath::new(worktree.workspace).ok())
        .unwrap_or_else(|| stored.workspace_path.clone())
}

/// A conversation is being deleted, its process closed: remove its own
/// worktree if it is a head with one.
pub(crate) async fn forget_head(state: &ServerState, session: &SessionId) {
    let Some((_, _, worktree)) = state.teams.head_worktree(session) else {
        return;
    };
    match isolation::remove(&worktree).await {
        Ok(()) => {
            let _ = state
                .teams
                .update_head(session, |entry| entry.worktree = None);
        }
        Err(error) => eprintln!("agentd: could not remove a deleted head's worktree: {error}"),
    }
}

/// Reclaim empty allocations only; missing records do not prove a worktree
/// disposable (including on subsequent starts after index recovery).
pub(crate) async fn sweep_worktrees(state: &ServerState) {
    let root = state.durable_store.lock().await.root().to_path_buf();
    isolation::remove_orphans(&root, &state.teams.worktree_paths()).await;
}

/// Why a conversation opens read-only: it is a head whose worktree Synchord
/// removed once its changes were merged back.
pub(crate) fn removed_worktree_reason(state: &ServerState, session: &SessionId) -> Option<String> {
    if let Some(reason) = state.runs.launch_refusal(session) {
        return Some(reason);
    }
    state.teams.merged_head(session).then(|| {
        "This member worked in its own worktree, which Synchord removed once its changes were merged back into its leader's checkout. Its conversation can be read here but not continued.".to_owned()
    })
}

/// The name users know an Agent by.
pub(crate) fn agent_name(agent: AgentKind) -> &'static str {
    crate::agent_registry::launch_for(agent).name
}

pub(crate) fn agent_id(agent: AgentKind) -> &'static str {
    match agent {
        AgentKind::Codex => "codex",
        AgentKind::Claude => "claude",
        AgentKind::Grok => "grok",
        AgentKind::Muse => "muse",
        AgentKind::Antigravity => "antigravity",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tool_offers_every_agent_the_service_hosts() {
        let definition = definition();
        let offered = definition["inputSchema"]["properties"]["agent"]["enum"].clone();
        for agent in AGENTS {
            assert!(
                offered
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|id| id == agent_id(agent)),
                "{agent:?}"
            );
        }
        // Members are named by list; the description says how.
        assert!(
            definition["description"]
                .as_str()
                .unwrap()
                .contains("action start {member, title, brief}")
        );
        assert!(definition["inputSchema"]["properties"]["member"].is_object());
        // Short enough to read whole; whether a CLI cuts longer MCP tool
        // descriptions is unmeasured.
        assert!(definition["description"].as_str().unwrap().len() < 2048);
    }

    #[test]
    fn the_claude_name_is_the_servers_tool() {
        assert_eq!(CLAUDE_TOOL, format!("mcp__{TOOL}__{TOOL}"));
    }
}
