/**
 * Agent-led delegation as the workbench holds it: one conversation
 * leads, heads on other Agents work. The service owns the team; these helpers
 * only fold what it reports into desktop state.
 */
import type { AgentKind } from "./generated/AgentKind";
import type { DurableSession } from "./generated/DurableSession";
import type { SessionTeam } from "./generated/SessionTeam";
import type { TeamHead } from "./generated/TeamHead";
import type { TeamMember } from "./generated/TeamMember";
import type { TeamSettings } from "./generated/TeamSettings";
import type { MarkState } from "./stateMarks";

/** Members one leader may have, all of them at work at once. */
export const MAX_MEMBERS = 4;
/** The time budgets offered per head, in minutes; the service allows 1 to 240. */
export const HEAD_BUDGETS = [10, 20, 30, 45, 60, 90, 120, 240] as const;

export const DEFAULT_TEAM: TeamSettings = { enabled: false, members: [], minutesPerHead: 30, worktrees: false };

/** How each state of a member is marked, wherever members are listed. */
export const HEAD_MARK: Record<TeamHead["status"], MarkState> = {
  starting: "waiting",
  running: "running",
  completed: "completed",
  failed: "failed",
  stopped: "cancelled",
  interrupted: "failed",
};

/**
 * How the service appends its team note to the user's message for a lead
 * without the team tool: after a `---` line, starting with these words.
 * The journal keeps the message as the Agent received it; the desktop shows
 * the user's words and folds the note away.
 */
const TEAM_NOTE_RULE = "\n\n---\n";
const TEAM_NOTE_START = "Synchord team: ";

/** A user's message and the team note Synchord appended to it, if any. */
export function splitTeamNote(prompt: string): { words: string; note?: string } {
  const at = prompt.lastIndexOf(TEAM_NOTE_RULE + TEAM_NOTE_START);
  return at < 0 ? { words: prompt } : { words: prompt.slice(0, at), note: prompt.slice(at + TEAM_NOTE_RULE.length) };
}

export function canLead(agent: AgentKind | undefined, leads: readonly AgentKind[]): boolean {
  return agent !== undefined && leads.includes(agent);
}

export function activeHeads(team: SessionTeam | undefined): TeamHead[] {
  return team?.heads.filter((head) => head.status === "starting" || head.status === "running") ?? [];
}

/**
 * Each member's name, as the service gives it and the leader uses it: its
 * Agent's id and its place among that Agent's members (`muse-1`, `muse-2`).
 */
export function memberNames(members: readonly TeamMember[]): string[] {
  const seen = new Map<AgentKind, number>();
  return members.map((member) => {
    const place = (seen.get(member.agent) ?? 0) + 1;
    seen.set(member.agent, place);
    return `${member.agent}-${place}`;
  });
}

/** One more member, on `agent` with its defaults, while there is room. */
export function addMember(settings: TeamSettings, agent: AgentKind): TeamSettings {
  return settings.members.length >= MAX_MEMBERS ? settings : { ...settings, members: [...settings.members, { agent }] };
}

export function removeMember(settings: TeamSettings, index: number): TeamSettings {
  return { ...settings, members: settings.members.filter((_, at) => at !== index) };
}

/**
 * One member changed. Another Agent has other models and permission modes,
 * so a member moved to one starts on its defaults; another model may not take
 * the effort, so a new model clears it.
 */
export function updateMember(settings: TeamSettings, index: number, change: Partial<TeamMember>): TeamSettings {
  const members = settings.members.map((member, at) => {
    if (at !== index) return member;
    if (change.agent && change.agent !== member.agent) return { agent: change.agent };
    const next: TeamMember = { ...member, ...change };
    if (change.model !== undefined && change.model !== member.model) delete next.reasoningEffort;
    if (!next.model) delete next.model;
    if (!next.reasoningEffort) delete next.reasoningEffort;
    if (!next.permissionMode) delete next.permissionMode;
    return next;
  });
  return { ...settings, members };
}

/** The settings the service would accept, or why not. */
export function teamSettingsProblem(settings: TeamSettings): "no_members" | "cap" | "budget" | undefined {
  if (settings.members.length > MAX_MEMBERS) return "cap";
  if (settings.minutesPerHead < 1 || settings.minutesPerHead > 240) return "budget";
  if (settings.enabled && settings.members.length === 0) return "no_members";
  return undefined;
}

/**
 * What a team change means for the rest of the workbench: which heads have a
 * live process now, which no longer do, and whether a head is a conversation
 * the desktop has not listed yet.
 */
export function teamChangeEffects(team: SessionTeam, sessions: readonly DurableSession[]): {
  live: string[];
  closed: string[];
  unlisted: boolean;
} {
  const known = new Set(sessions.map((session) => session.sessionId));
  return {
    live: team.heads.filter((head) => head.live).map((head) => head.sessionId),
    closed: team.heads.filter((head) => !head.live).map((head) => head.sessionId),
    unlisted: team.heads.some((head) => !known.has(head.sessionId)),
  };
}

/** The lead a head conversation belongs to, when it is listed. */
export function leadOf(saved: DurableSession, sessions: readonly DurableSession[]): DurableSession | undefined {
  const lead = saved.teamLead?.leadSessionId;
  return lead ? sessions.find((session) => session.sessionId === lead) : undefined;
}

/** One head's part of a reports turn, as the digest shows it. */
export interface HeadReport {
  handle: string;
  agent: string;
  title: string;
  status: TeamHead["status"] | string;
  /** What the status says more, such as why a head stopped. */
  detail?: string;
  /** Where its worktree's changes went, when it had one. */
  merged?: string;
  report: string;
}

const REPORT_HEADER = /^## (\S+) · ([^·\n]+?) · (.+?) — ([a-z ]+?)(?: \((.*)\))?$/;
const MERGE_STARTS = "Merged into your checkout|Conflicts to resolve in|Not merged into your checkout";
const MERGE_LINE = new RegExp(`^((?:${MERGE_STARTS}): .*|Its worktree had no changes to merge\\.)$`);

/**
 * A report's merge line as its sentences, each as the service wrote it
 * (team/heads.rs: what was merged, what conflicts, what had nowhere to go),
 * so each is read in the reader's language.
 */
export function mergeSentences(line: string): string[] {
  return line.split(new RegExp(`(?<=\\.) (?=(?:${MERGE_STARTS}): )`));
}

/**
 * The reports Synchord hands a block lead (`origin: team`), read back into
 * one entry per head, as Droppy Code's reports popover does. The closing
 * paragraph is the lead's own instruction, not the heads' report, so it is
 * left out; "Not started" lines are kept.
 */
export function parseHeadReports(prompt: string): { heads: HeadReport[]; notStarted: string[] } {
  const heads: HeadReport[] = [];
  const notStarted: string[] = [];
  let current: HeadReport | undefined;
  let body: string[] = [];
  let inNotStarted = false;
  const finish = () => {
    if (!current) return;
    const lines = body.join("\n").trim().split("\n");
    if (lines[0] && MERGE_LINE.test(lines[0].trim())) {
      current.merged = lines.shift()!.trim();
    }
    current.report = lines.join("\n").trim();
    heads.push(current);
    current = undefined;
    body = [];
  };
  for (const line of prompt.split("\n")) {
    const header = line.match(REPORT_HEADER);
    if (header) {
      finish();
      inNotStarted = false;
      current = { handle: header[1], agent: header[2].trim(), title: header[3].trim(), status: header[4].trim(), ...(header[5] ? { detail: header[5] } : {}), report: "" };
      continue;
    }
    if (line.startsWith("Not started:")) { finish(); inNotStarted = true; continue; }
    if (line.startsWith("Build on these reports")) { finish(); inNotStarted = false; continue; }
    if (inNotStarted) { if (line.startsWith("- ")) notStarted.push(line.slice(2)); continue; }
    if (current) body.push(line);
  }
  finish();
  return { heads, notStarted };
}

/** How long a head has worked, for the strip: seconds, then minutes. */
export function headElapsed(head: Pick<TeamHead, "startedAtUnixMs" | "finishedAtUnixMs">, now: number): number {
  return Math.max(0, (head.finishedAtUnixMs ?? now) - head.startedAtUnixMs);
}

/**
 * The heads of the lead's latest round: those started after every earlier
 * head had finished. A lead that delegates again and again keeps each round's
 * heads in its record; the strip shows the round at hand, not all of them.
 */
export function currentRound(heads: readonly TeamHead[]): TeamHead[] {
  const ordered = [...heads].sort((left, right) => left.startedAtUnixMs - right.startedAtUnixMs);
  let start = 0;
  let lastEnd = -Infinity;
  ordered.forEach((head, index) => {
    if (index > 0 && head.startedAtUnixMs > lastEnd) start = index;
    const end = head.status === "starting" || head.status === "running" ? Infinity : head.finishedAtUnixMs ?? head.startedAtUnixMs;
    lastEnd = Math.max(lastEnd, end);
  });
  return ordered.slice(start);
}
