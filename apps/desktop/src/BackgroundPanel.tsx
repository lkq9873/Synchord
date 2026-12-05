import type { ReactNode } from "react";

import { Icon } from "./Icon";
import type { AgentKind } from "./generated/AgentKind";
import type { SessionTasks } from "./generated/SessionTasks";
import type { SessionTeam } from "./generated/SessionTeam";
import type { TeamHeadDetail } from "./generated/TeamHeadDetail";
import { useUiText } from "./locale";
import { BackgroundTasks } from "./SessionTasksStrip";
import { TeamMembers, type RenderAvatar } from "./SessionTeamPanel";
import { markShown, type BackgroundSummary } from "./backgroundWork";
import { shelveTasks } from "./taskShelf";
import type { BackgroundShelf } from "./useBackgroundShelf";

/**
 * Beside the composer, while the conversation has background work: how many
 * run, quiet once all finished, and a warning when a member waits for an
 * answer or something failed that the user has not looked at. It opens the
 * background view, as Claude's and Codex's desktops do.
 */
export function BackgroundMark({ summary, open, onToggle }: {
  summary: BackgroundSummary;
  open: boolean;
  onToggle: () => void;
}) {
  const text = useUiText().background;
  if (!markShown(summary)) return null;
  const attention = summary.waiting.length > 0 ? "waiting" : summary.failed.length > 0 ? "failed" : undefined;
  const said = text.mark(summary.running, summary.waiting.length, summary.failed.length) || text.idle;
  const quiet = summary.running === 0 && !attention;
  return <button aria-label={`${text.title}: ${said}`} aria-pressed={open}
    className={`background-mark${summary.running > 0 ? " is-running" : ""}${attention ? ` is-${attention}` : ""}${quiet ? " is-quiet" : ""}`}
    onClick={onToggle} title={said} type="button">
    <Icon name={attention ? "warning" : "hourglass"} size={13} />
    {summary.running > 0 && <span className="background-mark-count">{summary.running}</span>}
  </button>;
}

/**
 * The background view of the right-hand dock: the members of a team the
 * conversation leads, and its own background tasks, each with its state and
 * output, Open and Stop, what finished folded under Completed. In a member's
 * conversation it names its leader; in Grok Build's, the conversations live
 * beside it on its process lead.
 */
export function BackgroundPanel({ sessionId, tasks, tasksConnected, shelf, team, teamConnected, waiting, agentName, modeName, renderAvatar, memberOf, roster, onOpenMember, onStopMembers, onMergeMember, loadMember }: {
  sessionId: string;
  tasks: SessionTasks | undefined;
  /** Whether the conversation's Agent runs, so its tasks are observed. */
  tasksConnected: boolean;
  /** What the user looked at and cleared here (`useBackgroundShelf`). */
  shelf?: Pick<BackgroundShelf, "raised" | "cleared" | "clear">;
  team: SessionTeam | undefined;
  teamConnected: boolean;
  waiting: ReadonlySet<string>;
  agentName: (agent: AgentKind) => string;
  /** A permission mode as its Agent names it. */
  modeName?: (agent: AgentKind, mode: string) => string;
  renderAvatar?: RenderAvatar;
  memberOf?: { title: string; onOpen: () => void };
  /** Grok Build's process roster (`ResidentRoster`), drawn first. */
  roster?: ReactNode;
  onOpenMember: (sessionId: string) => void;
  onStopMembers: (headSessionId?: string) => Promise<void>;
  onMergeMember?: (headSessionId: string) => Promise<void>;
  loadMember: (headSessionId: string) => Promise<TeamHeadDetail>;
}) {
  const text = useUiText();
  const hasTasks = Boolean(tasks) && !shelveTasks(tasks, { observed: tasksConnected && Boolean(tasks?.observing), raised: shelf?.raised, cleared: shelf?.cleared }).empty;
  const hasMembers = Boolean(team?.heads.length);
  return <div className="background-view">
    {roster}
    {memberOf && <p className="background-member-of">
      <Icon name="team" size={13} />
      <span title={memberOf.title}>{text.team.headOf(memberOf.title)}</span>
      <button className="text-button" onClick={memberOf.onOpen} type="button">{text.team.openLead}</button>
    </p>}
    <TeamMembers agentName={agentName} connected={teamConnected} loadDetail={loadMember} modeName={modeName} onMerge={onMergeMember} onOpen={onOpenMember} onStop={onStopMembers}
      renderAvatar={renderAvatar} team={team} waiting={waiting} />
    <BackgroundTasks cleared={shelf?.cleared} connected={tasksConnected} onClear={shelf?.clear} raised={shelf?.raised} sessionId={sessionId} tasks={tasks} />
    {!hasTasks && !hasMembers && <div className="inspector-empty">{text.background.empty}</div>}
  </div>;
}
