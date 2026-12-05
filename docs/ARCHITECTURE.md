# Architecture

A map of the source as of November 2026: who owns what at run time, where each
area's code is, and the rules the parts keep between them. It describes the
code; it does not ask that any current design be kept.

## Runtime ownership

```text
React workbench (apps/desktop/src)
    | one typed desktop-host contract
Electron host (apps/desktop/electron)
    | JSON-RPC over stdio, one connection per service
agentd: the Windows service (agentd.exe), the WSL one (agentd, through wsl.exe), or both;
        on Linux, agentd as a direct child
    | one adapter per Agent and transport
The Agent's own program (a CLI, an app-server or a language server) and its workspace
```

`agentd` (`crates/agentd`) owns the Agents' processes, every conversation's
state and record, approvals, workspace operations, Git, worktrees and
terminals. It is platform-neutral: paths it receives are in the namespace of
the machine it runs on, and nothing in it knows whether a desktop is drawing
it. The desktop host owns native windows, starting and supervising the
services, and converting paths between Windows and WSL. The workbench reads
Synchord's own types (`crates/synchord-protocol`, generated into
`apps/desktop/src/generated`); a vendor's protocol types stay inside its
adapter.

On Windows the Agents run either on Windows itself, through `agentd.exe`, or
inside WSL, through the Linux `agentd` started with `wsl.exe`; a desktop can
run both at once. Each service has its own process, state directory and
Agents, and every project belongs to one of them. The host's service hub keeps
the rules of that arrangement: a call about a conversation, terminal or project
goes to the service that reported it, an approval's answer to the service that
asked, and neither side is the default.

The workbench reaches its host through one contract and nothing else:
`desktopHostContract.ts` declares the commands, the events and which window
surface may use each, and `desktopHost.ts` resolves the Electron bridge or
reports that no host is present -- a plain browser tab, or a test. An action the
host does not implement refuses rather than resolving with nothing.

## Where the code is

| Area | Code entry points |
| --- | --- |
| Wire types, domain events and generated bindings | [protocol crate](../crates/synchord-protocol/src/), [domain.rs](../crates/synchord-protocol/src/domain.rs), [api.rs](../crates/synchord-protocol/src/api.rs), [generated TS](../apps/desktop/src/generated/) |
| RPC dispatch and conversation ownership | [main.rs](../crates/agentd/src/main.rs), [session.rs](../crates/agentd/src/session.rs), [session_start.rs](../crates/agentd/src/session_start.rs), [session_open.rs](../crates/agentd/src/session_open.rs), [shared_host.rs](../crates/agentd/src/shared_host.rs) |
| The adapters | [codex_session.rs](../crates/agentd/src/codex_session.rs), [claude_session.rs](../crates/agentd/src/claude_session.rs), [antigravity_server.rs](../crates/agentd/src/antigravity_server.rs), [acp_session.rs](../crates/agentd/src/acp_session.rs) (Grok Build), [muse_msp_session.rs](../crates/agentd/src/muse_msp_session.rs) |
| Records and recovery | [persistence.rs](../crates/agentd/src/persistence.rs), [event_journal.rs](../crates/agentd/src/event_journal.rs), [session_snapshot.rs](../crates/agentd/src/session_snapshot.rs), [session_deletion.rs](../crates/agentd/src/session_deletion.rs) |
| Agent discovery, accounts, allowances and updates | [agent_registry.rs](../crates/agentd/src/agent_registry.rs), [agent_health.rs](../crates/agentd/src/agent_health.rs), [agent_auth.rs](../crates/agentd/src/agent_auth.rs), [agent_update.rs](../crates/agentd/src/agent_update.rs), [grok_update.rs](../crates/agentd/src/grok_update.rs), [model_catalog.rs](../crates/agentd/src/model_catalog.rs) |
| Files, Git, worktrees and terminals | [workspace.rs](../crates/agentd/src/workspace.rs), [git.rs](../crates/agentd/src/git.rs), [worktree.rs](../crates/agentd/src/worktree.rs), [relocation.rs](../crates/agentd/src/relocation.rs), [turn_attribution.rs](../crates/agentd/src/turn_attribution.rs), [terminal.rs](../crates/agentd/src/terminal.rs), [pull_requests.rs](../crates/agentd/src/pull_requests.rs) |
| Each Agent's own history, read and continued | [native_history/](../crates/agentd/src/native_history/), [passive_sessions.rs](../crates/agentd/src/passive_sessions.rs), [conversation_search.rs](../crates/agentd/src/conversation_search.rs); in the host, the vendors' desktop-app stores ([codexDesktopStore.ts](../apps/desktop/electron/host/codexDesktopStore.ts), [claudeDesktopStore.ts](../apps/desktop/electron/host/claudeDesktopStore.ts), [antigravityDesktopStore.ts](../apps/desktop/electron/host/antigravityDesktopStore.ts)) |
| Token usage | [usage_stats.rs](../crates/agentd/src/usage_stats.rs) and its [ledger](../crates/agentd/src/usage_stats/), [UsageStatsDialog.tsx](../apps/desktop/src/UsageStatsDialog.tsx) |
| Reviews by another Agent | [review.rs](../crates/synchord-protocol/src/review.rs) (wire), [review.rs](../crates/agentd/src/review.rs), [review/](../crates/agentd/src/review/), [ReviewPanel.tsx](../apps/desktop/src/ReviewPanel.tsx) |
| Teams, competitions and discussions | [team.rs](../crates/agentd/src/team.rs), [team/](../crates/agentd/src/team/), [runs.rs](../crates/agentd/src/runs.rs), [runs/](../crates/agentd/src/runs/), [CollaborateMenu.tsx](../apps/desktop/src/CollaborateMenu.tsx), [CollaborationPanel.tsx](../apps/desktop/src/CollaborationPanel.tsx), [SessionTeamPanel.tsx](../apps/desktop/src/SessionTeamPanel.tsx) |
| Side conversations, plans, memory, schedules | [side_conversation.rs](../crates/agentd/src/side_conversation.rs), [saved_sides.rs](../crates/agentd/src/saved_sides.rs), [plans.rs](../crates/agentd/src/plans.rs), [memories.rs](../crates/agentd/src/memories.rs), [memory_files.rs](../crates/agentd/src/memory_files.rs), [schedules.rs](../crates/agentd/src/schedules.rs) |
| Desktop-host contract (renderer side) | [desktopHostContract.ts](../apps/desktop/src/desktopHostContract.ts), [desktopHost.ts](../apps/desktop/src/desktopHost.ts), [rpc.ts](../apps/desktop/src/rpc.ts) |
| Desktop host and its services | [main.ts](../apps/desktop/electron/main.ts), [preload.ts](../apps/desktop/electron/preload.ts), [serviceHub.ts](../apps/desktop/electron/host/serviceHub.ts), [serviceSelection.ts](../apps/desktop/electron/host/serviceSelection.ts), [agentdCommand.ts](../apps/desktop/electron/host/agentdCommand.ts), [agentdBridge.ts](../apps/desktop/electron/host/agentdBridge.ts), [jsonRpc.ts](../apps/desktop/electron/host/jsonRpc.ts), [wslProbe.ts](../apps/desktop/electron/host/wslProbe.ts), [workspacePath.ts](../apps/desktop/electron/host/workspacePath.ts) |
| Conversation and workbench state | [App.tsx](../apps/desktop/src/App.tsx), [sessionHydration.ts](../apps/desktop/src/sessionHydration.ts), [ConversationTranscript.tsx](../apps/desktop/src/ConversationTranscript.tsx), [TurnTimeline.tsx](../apps/desktop/src/TurnTimeline.tsx) |
| Composer and its choices | [ComposerInput.tsx](../apps/desktop/src/ComposerInput.tsx), [ComposerConfigPicker.tsx](../apps/desktop/src/ComposerConfigPicker.tsx) |
| Approvals and what they allow | [domain.rs](../crates/synchord-protocol/src/domain.rs) `ApprovalDetail`/`ApprovalEscalation`, the adapters, [ApprovalDetailView.tsx](../apps/desktop/src/ApprovalDetailView.tsx) |
| Pictures: tool results and sent attachments | [tool_images.rs](../crates/agentd/src/tool_images.rs), [attachments.rs](../crates/agentd/src/attachments.rs), [ToolImages.tsx](../apps/desktop/src/ToolImages.tsx) |
| The panel's web pages and vendors' web apps | [webPages.ts](../apps/desktop/electron/host/webPages.ts), [webApps.ts](../apps/desktop/electron/host/webApps.ts), [webHistory.ts](../apps/desktop/electron/host/webHistory.ts), [webDownloads.ts](../apps/desktop/electron/host/webDownloads.ts), [WebPagePane.tsx](../apps/desktop/src/WebPagePane.tsx), [NewTabPage.tsx](../apps/desktop/src/NewTabPage.tsx) |
| Desktop tools: the Agent browser and the Windows tool | [desktop_tools.rs](../crates/synchord-protocol/src/desktop_tools.rs) (wire), [desktop_tools.rs](../crates/agentd/src/desktop_tools.rs), [desktop_mcp.rs](../crates/agentd/src/desktop_mcp.rs), [browserPanes.ts](../apps/desktop/electron/host/browserPanes.ts), [browserTools.ts](../apps/desktop/electron/host/browserTools.ts), [windowsTools.ts](../apps/desktop/electron/host/windowsTools.ts), [windowsHelper.ts](../apps/desktop/electron/host/windowsHelper.ts), [windows-ui.ps1](../apps/desktop/electron/resources/windows-ui.ps1) |
| The companion | [CompanionApp.tsx](../apps/desktop/src/CompanionApp.tsx), [clipDirector.ts](../apps/desktop/src/clipDirector.ts), [companionClips.ts](../apps/desktop/src/companionClips.ts), [companionPacks.json](../apps/desktop/src/companionPacks.json), [companionPacks.ts](../apps/desktop/electron/host/companionPacks.ts), [desktopWindows.ts](../apps/desktop/electron/host/desktopWindows.ts) |
| Phone gateway on the desktop | [phone/](../apps/desktop/electron/host/phone/), [relay/](../apps/desktop/electron/host/relay/), [phoneContract.ts](../apps/desktop/src/phoneContract.ts), [PhoneAccessPanel.tsx](../apps/desktop/src/PhoneAccessPanel.tsx) |
| Android app and its shared client | [apps/mobile](../apps/mobile/), [packages/phone-client](../packages/phone-client/) |
| Phone relay | [services/relay](../services/relay/) |
| Desktop profile transfer | [desktopMigration.ts](../apps/desktop/src/desktopMigration.ts), [DesktopMigrationPanel.tsx](../apps/desktop/src/DesktopMigrationPanel.tsx) |

## How each Agent is reached

A conversation's Agent and its transport are separate facts, and the service's
create request names both. Today there are five Agents; adding one means an
adapter that turns its protocol into Synchord's events, its discovery and
account readings, and its names in the interface.

| Agent | Transport |
| --- | --- |
| Codex | Its app-server, one process for every conversation ([shared_host.rs](../crates/agentd/src/shared_host.rs) routes by thread) |
| Claude Code | The CLI's stream JSON, a process per conversation |
| Antigravity | The language server Antigravity's desktop runs, spoken to over its local Connect JSON; one server per service, installed under the Agent's home by Agent updates rather than bundled |
| Grok Build | ACP, one process per permission mode. In every mode but full access it is also per folder, because the sandbox takes the folder the process starts in for the workspace |
| Muse Code | MSP, Muse's own session protocol |

Transports that were replaced keep their conversations readable: such a
conversation opens read-only, under its original id, rather than being moved
onto the new transport. Each Agent's commands, models, modes and vendor
metadata extend what its protocol carries; whether a feature is available must
agree between discovery, the running conversation and the interface.

## State, recovery and permissions

A live conversation keeps its workspace, Agent and transport across turns,
cancellation, approvals and recovery. When an Agent cannot resume one, that is
said; the person can choose to start a new conversation instead, but a new
conversation or another account is never put in an old one's place silently.

Each service keeps its conversations, records, projects and settings in its own
state directory: `SYNCHORD_STATE_DIR` when set, else `$XDG_STATE_HOME/synchord`
or `~/.local/state/synchord`; the Windows service, started by the desktop, uses
`%LOCALAPPDATA%\Synchord\state`. Sign-in stays the vendors': every Agent uses
its own login in its own home. The desktop's presentation settings live in the
host's profile. The last Agent discovery is kept too, so the desktop connects
on the saved list (`agent.list` with `cached`) and asks every Agent again
behind it.

A conversation's record is a journal, checkpointed into a snapshot that keeps a
small head beside immutable blocks of finished turns. What is recorded whole
each time it changes -- a turn's diff, tasks, commands, settings -- keeps only
its latest copies; a journal that fills sheds what it repeats, a snapshot that
would pass its limit gives up the detail of its oldest tool calls first, and an
event that still cannot be saved is said in the conversation
(`event_journal.rs`).

Workspace roots and reviewed Git revisions bound operations; managed worktrees
track their own ownership. Every git the service starts is built by
[git/own.rs](../crates/agentd/src/git/own.rs): no fsmonitor, hooks from a folder
of the service's own, and each program a repository's own configuration names
(filters, merge drivers, credential helpers, `core.sshCommand`) set back to the
system and global value, so nothing an Agent writes into a repository makes
Synchord's own git run a command; a test fails if git is started elsewhere.
The person may turn the repository's own hooks on for the commands that change
it at their word -- a commit, a push, a branch switch, a merge, a new worktree
-- and only those (Settings → General → Git,
[git/repository_hooks.rs](../crates/agentd/src/git/repository_hooks.rs)).
Approvals and questions belong to an active
conversation and turn, and an answer reaches only the service and Agent that
asked. A failed or exited Agent settles the turn and its pending questions.

## A turn's evidence

`ToolCall` carries an optional `kind` and a Synchord-owned `ToolDetail`
(command, file changes, MCP call, text), and `PlanUpdated` carries a plan; an
event without a detail means "unchanged", so detail-less adapters and old
records read as before. Adapters bound every text with `tool_text.rs` before it
is recorded, and command output is kept to a head and a tail. Each adapter fills
detail from what its stream carries: Codex, Claude Code and Grok Build report
commands, diffs and tool results; Antigravity's state stream and Muse's tool
items report commands with their output and the files an edit wrote, and the
edit itself is read from the vendor (Muse's patch reference, Antigravity's turn
diff). An approval carries the same detail plus any access it would grant
beyond that call -- a network host, a path outside the sandbox, a write root,
terminal input.

A turn's diff comes from what its tools reported, never from the current Git
state, so a shell edit that reported nothing is not in it. Tool images and a
message's pictures are kept beside the conversation, outside its record, read
by id and bounded in size and number. The Markdown export reads the same
rendered turns: commands, outputs, file changes, MCP data, plans and diffs, with
missing evidence said to be missing.

## Desktop surfaces

Vendors' web apps and the person's own web pages are tabs of the workbench's
panel, each a WebContentsView with no preload: the vendors' on their own
persistent sessions, the person's on one shared session apart from them. A
page can be lent to a conversation from its tab; it then stands in for that
conversation's Agent browser, bound to its site, its actions asked about as
that browser's are. Remote content gets no local privilege; local pages carry a CSP and
IPC checks the frame, the surface's exact URL and its allowed commands.

The Agent browser and the Windows tool reach every Agent that takes an MCP
server through `desktop_mcp.rs`, a loopback server per conversation inside
`agentd`, and Codex through its dynamic tools. Every call is prepared without
acting, shown in the approval dialog with the exact page or window, and carried
out once on acceptance. It is not asked about when allowed already (for the
conversation, or on a site always allowed) or when the conversation is in full
access, its Agent's approve-everything mode outside any sandbox
(`full_access.rs`). Cancellation, turn completion and lost connections
withdraw it. The Windows tool works through UI Automation in a PowerShell
helper and refuses Synchord's own windows, credential prompts and password
fields. Antigravity's browser subagent gets a browser of its own through
`agentd`'s relay.

The companion is a window of its own that plays a character's clips (stacked
VP9 WebMs drawn with WebGL) as the Agents work. Synchord-chan's clips ship with
the app; other characters' sets are downloaded when chosen, from the releases
`companionPacks.json` names, and a file is kept only when its size and SHA-256
match.

## Phones

The desktop host runs a phone gateway on loopback. Phones reach it through a
relay deployed to the person's own Cloudflare account (`services/relay`): the
desktop dials out to a room there, and everything between a phone and the
desktop is sealed with keys the relay never holds. Pairing is a QR code or a
typed code; each phone has a key of its own and can be revoked. A phone may
read what an allowlist names and do what the gateway's command ledger allows
(send, stop, answer, manage conversations and runs), each command once.
Notifications go through the person's own Firebase project with generic words
and an opaque id. The Android app (`apps/mobile`) and the shared client
(`packages/phone-client`) are the phone side; an earlier phone web page is kept
in `apps/desktop/phone` and reached over a Tailscale address set up before.

## Desktop data transfer

Moving the desktop's own data between profiles is a versioned operation of the
workbench, independent of the services' state. Known records are checked by
their feature's validators, a backup is written before anything is replaced,
and an import stopped part way is reported at the next launch and can be
recovered from that backup. Browser data, credentials and the Agents'
conversations are not transferred.
