import type { SkillInvocation } from "./generated/SkillInvocation";
import { classifyAgentError, type ActionableAgentError } from "./agentErrors";
import type { SessionEvent } from "./generated/SessionEvent";
import type { SessionEventKind } from "./generated/SessionEventKind";
import type { TurnStatus } from "./generated/TurnStatus";
import type { TurnId } from "./generated/TurnId";
import type { TurnOrigin } from "./generated/TurnOrigin";
import type { AttachmentSummary } from "./generated/AttachmentSummary";
import type { ContextMentionSummary } from "./generated/ContextMentionSummary";
import type { PlanEntry } from "./generated/PlanEntry";
import type { NoticeLevel } from "./generated/NoticeLevel";
import type { ToolCallStatus } from "./generated/ToolCallStatus";
import type { ToolDetail } from "./generated/ToolDetail";
import type { ToolKind } from "./generated/ToolKind";
import type { ToolText } from "./generated/ToolText";
import { canonicalTextEvents } from "./transcriptText";

/** One tool call as the transcript shows it: the latest of its events. */
export interface ToolActivity {
  id: string;
  title: string;
  status: ToolCallStatus;
  kind?: ToolKind;
  detail?: ToolDetail;
}

/**
 * One piece of a turn, in the order the Agent produced it.
 *
 * A turn used to render as all of its thinking followed by all of its text,
 * with its tool calls reduced to a boolean. The Agent's own order -- reason,
 * run a command, read the result, edit, explain -- is what makes a coding turn
 * followable, and the event sequence already records it.
 */
/** One retained answer chunk: its event and its length in UTF-16 code units. */
export interface AnswerChunk { seq: number; length: number }

export type TurnSegment =
  /**
   * The Agent's words. `chunks` says which retained message chunk each part
   * came from, in order, with its UTF-16 length: what an answer's feedback
   * names. Absent where the text is not the Agent's
   * answer (a command's output) or was folded from a snapshot.
   */
  | { type: "text"; key: string; text: string; chunks?: AnswerChunk[] }
  | { type: "thought"; key: string; text: string }
  | { type: "tool"; key: string; tool: ToolActivity }
  | { type: "plan"; key: string; entries: PlanEntry[]; explanation?: string }
  | { type: "notice"; key: string; level: NoticeLevel; text: string }
  /** What the person sent into the running turn, where it landed in the Agent's work. */
  | { type: "steered"; key: string; prompt: string; skill?: SkillInvocation; attachments?: AttachmentSummary[]; mentions?: ContextMentionSummary[] };

export interface ConversationTurn {
  skill?: SkillInvocation;
  turnId: TurnId;
  prompt: string;
  attachments: AttachmentSummary[];
  /** Antigravity's `@` references the message went with (a past conversation, a terminal, a rule). */
  mentions?: ContextMentionSummary[];
  /** Absent for a turn the user started; set when the Agent began it itself. */
  origin?: TurnOrigin;
}

/**
 * Adopt a turn the Agent has started that the live view does not know about.
 *
 * `turn.start` has a 15-second Desktop ceiling and a Git mutation can hold
 * `agentd`'s global session gate for the full 45-second budget, so the response
 * can be abandoned while the request itself runs to completion -- the Desktop
 * drops its future, not the request. Every piece of live turn state used to be
 * set from that response alone, so the Agent's whole reply rendered nowhere,
 * the Stop control never appeared, and the turn could only be recovered by
 * reopening the session.
 *
 * `TurnStarted` already carries the prompt and the attachments, so the event is
 * enough. Returns the list unchanged when the turn is already known, because the
 * event normally arrives *before* the response it duplicates.
 */
/**
 * Add a turn to the transcript, once.
 *
 * Two paths reach here for the same turn: the `turn.start` response and the
 * `turn_started` event agentd emits *before* it answers. Only the event path
 * used to check, so whenever the notification won the race -- which is the
 * normal order -- the response appended a second entry with the same id, and
 * the transcript drew one prompt and one answer twice.
 *
 * Reported three times as "one message, two messages". The turn ids in the
 * durable snapshot never doubled; only the rendering did.
 */
export function adoptTurn(turns: ConversationTurn[], turn: ConversationTurn): ConversationTurn[] {
  const existing = turns.find((item) => item.turnId === turn.turnId);
  if (!existing) return [...turns, turn];
  // What the first arrival lacked and the second carries is kept, not dropped.
  const skill = !existing.skill && turn.skill ? { skill: turn.skill } : {};
  const mentions = !existing.mentions?.length && turn.mentions?.length ? { mentions: turn.mentions } : {};
  return Object.keys(skill).length || Object.keys(mentions).length ? turns.map((item) => item === existing ? { ...item, ...skill, ...mentions } : item) : turns;
}

export function adoptStartedTurn(turns: ConversationTurn[], event: SessionEvent): ConversationTurn[] {
  if (event.event.type !== "turn_started" || !event.turnId) return turns;
  return adoptTurn(turns, {
    turnId: event.turnId,
    prompt: event.event.prompt,
    attachments: event.event.attachments,
    ...(event.event.mentions?.length ? { mentions: event.event.mentions } : {}),
    ...(event.event.skill ? { skill: event.event.skill } : {}),
    ...(event.event.origin ? { origin: event.event.origin } : {}),
  });
}

export type TurnRetry = Extract<SessionEventKind, { type: "turn_retry_scheduled" }>;

/**
 * How a `!` command Synchord ran ends its turn (composer_shell.rs, session.rs):
 * an exit, a failure to run, its approval refused or the command cancelled,
 * each said in its row. Codex runs its own `!` commands, which end as its turns do.
 */
const SHELL_ENDINGS: ReadonlySet<string> = new Set(["synchord_user_shell", "shell_failed", "shell_approval_refused", "shell_cancelled"]);

/**
 * The turns the Agent's conversation no longer holds: each rewind
 * (`conversation_rewound`) takes its turn and every turn begun before it that
 * followed out of the Agent's context. The record keeps them; they are drawn
 * folded and offer nothing to act on.
 */
export function rewoundTurnIds(events: SessionEvent[]): Set<string> {
  const started: string[] = [];
  const rewound = new Set<string>();
  for (const event of events) {
    if (event.event.type === "turn_started" && event.turnId) started.push(event.turnId);
    else if (event.event.type === "conversation_rewound") {
      const at = started.indexOf(event.event.to_before);
      if (at >= 0) for (const turnId of started.slice(at)) rewound.add(turnId);
    }
  }
  return rewound;
}

export interface RenderedTurn extends ConversationTurn {
  /** No longer in the Agent's conversation: a rewind took it out. */
  rewound?: boolean;
  /** The model this message alone was sent on (`/model <model> <message>`), its menu value. */
  modelForTurn?: string;
  /** That model's name in the conversation's menu, where it still lists it. */
  modelForTurnName?: string;
  timing?: { startedAtUnixMs: number; elapsedMs?: number };
  retry?: TurnRetry;
  /**
   * Prompts the user injected into this turn while it was running.
   *
   * Steering starts no turn, so these had nowhere to render: the reply arrived
   * inside the running turn's output and the message that asked for it was
   * invisible. A delivered steer and one that silently failed looked identical,
   * which is how the dead code path went unnoticed in use.
   *
   * Each is also a `steered` segment where it landed in the Agent's work,
   * which is where it is drawn (at the top of the turn
   * it read as not having been sent; what the Agent says next belongs under
   * it). This list remains for copying, search and export.
   */
  steeredPrompts: string[];
  steeredSkills?: (SkillInvocation | undefined)[];
  /**
   * The turn in the Agent's order. `assistantText` and `thoughtText` remain
   * the whole text of each channel for copying, search, export and handoff.
   */
  segments: TurnSegment[];
  /** Latest Agent-reported aggregated diff, including an explicitly empty one. */
  diff?: ToolText;
  assistantText: string;
  thoughtText: string;
  commandOutput: boolean;
  /**
   * The turn ended cleanly having produced nothing at all -- no prose, no
   * thinking, no tool call, no command output, and no error to explain it.
   *
   * That is never a normal answer, and it reached a user as a bland "completed"
   * once: Claude Code's OAuth session had expired, its ACP wrapper classified
   * the failure only by matching the literal text `Please run /login`, and the
   * different wording it actually emitted escaped into the ordinary lane. The
   * turn arrived here as `completed` with no content, and the workbench said so
   * and nothing more. Diagnosing it took an hour of reading durable events.
   *
   * Distinct from having no *text*: a turn that only ran tools produced
   * something, and saying otherwise would cry wolf on an ordinary turn.
   */
  producedNothing: boolean;
  terminalStatus?: TurnStatus;
  /** Ended by Synchord's service stopping mid-turn (`stop_reason` `service_interrupted`, recorded when the conversation is next opened), not by the person. */
  interrupted?: boolean;
  /** A `!` command Synchord ran itself: no Agent holds it, so nothing rewinds to it. */
  synchordShell?: boolean;
  errorMessage?: string;
  actionableError?: ActionableAgentError;
}

/**
 * Assemble what each turn renders, in one pass over the events.
 *
 * This used to be a `useMemo` in `App.tsx` that called `events.filter` once per
 * conversation turn, and `setEvents` builds a new array for every streamed
 * chunk -- so the whole thing recomputed on every chunk, at O(turns x events).
 * Measured before the change: 3.47ms per render at 50 turns, 10.65ms at 100,
 * 33.89ms at 200, which is about 4.1s of main thread for one 120-chunk answer
 * arriving in a 200-turn session.
 *
 * Grouping once by turn id makes it O(events + turns). It lives here rather
 * than in `App.tsx` for the reason an earlier decision records: the component has no test file,
 * so a decision that needs a test has to move somewhere that has one.
 *
 * With `cache`, a turn whose own events and prompt are unchanged comes back as
 * the same object as last time, so the transcript redraws only the turn that
 * changed: redrawing every turn on every chunk kept the window from scrolling
 * in a long conversation with its tools' output open.
 */
export function projectRenderedTurns(
  turns: ConversationTurn[],
  events: SessionEvent[],
  cache?: RenderedTurnCache,
): RenderedTurn[] {
  events = canonicalTextEvents(events);
  const rewound = rewoundTurnIds(events);
  const byTurn = new Map<string, SessionEvent[]>();
  for (const event of events) {
    if (!event.turnId) continue;
    const group = byTurn.get(event.turnId);
    if (group) group.push(event);
    else byTurn.set(event.turnId, [event]);
  }

  const rendered = turns.map((turn) => {
    const turnEvents = byTurn.get(turn.turnId) ?? [];
    // Every change to a turn's events brings an event with a new sequence
    // number: a new chunk, or one that replaces earlier ones.
    let latest = -1;
    let total = 0;
    for (const event of turnEvents) {
      latest = Math.max(latest, event.seq);
      total += event.seq;
    }
    const gone = rewound.has(turn.turnId);
    const stamp = `${turnEvents.length}:${latest}:${total}:${gone ? "rewound" : ""}`;
    const cached = cache?.get(turn.turnId);
    if (cached && cached.turn === turn && cached.stamp === stamp) return cached.rendered;
    const projected = gone ? { ...projectTurn(turn, turnEvents), rewound: true } : projectTurn(turn, turnEvents);
    cache?.set(turn.turnId, { turn, stamp, rendered: projected });
    return projected;
  });
  if (cache) {
    const kept = new Set(turns.map((turn) => turn.turnId));
    for (const turnId of cache.keys()) if (!kept.has(turnId)) cache.delete(turnId);
  }
  return rendered;
}

/** Each turn's last projection, by turn id, with what it was made from. */
export type RenderedTurnCache = Map<string, { turn: ConversationTurn; stamp: string; rendered: RenderedTurn }>;

function projectTurn(turn: ConversationTurn, turnEvents: SessionEvent[]): RenderedTurn {
  let assistantText = "";
  let thoughtText = "";
  let commandOutput = false;
  let sawToolCall = false;
  const steeredPrompts: string[] = [];
  const steeredSkills: (SkillInvocation | undefined)[] = [];
  let terminalStatus: TurnStatus | undefined;
  let terminalStopReason: string | undefined;
  let terminalFailed = false;
  let protocolErrorMessage: string | undefined;
  // Where the last protocol error came, and the Agent's last work: an error it
  // went on from (Codex's "Reconnecting... 2/5", then the rest of its reply
  // and tools) did not end the turn, and reads as no failure.
  let protocolErrorSeq = -1;
  let workSeq = -1;
  let retry: TurnRetry | undefined;
  let retrySeq = -1;
  let progressSeq = -1;
  const segments: TurnSegment[] = [];
  let diff: ToolText | undefined;
  let timing: RenderedTurn["timing"];
  let modelForTurn: string | undefined;
  const toolSegments = new Map<string, number>();
  let planSegment: number | undefined;
  const appendText = (type: "text" | "thought", text: string, seq: number, answer = false) => {
    const last = segments.at(-1);
    if (last?.type === type) {
      // A command's output in the same run makes the whole run unattributable.
      const chunks = type === "text" && last.type === "text" && last.chunks && answer ? [...last.chunks, { seq, length: text.length }] : undefined;
      segments[segments.length - 1] = { ...last, text: last.text + text, ...(type === "text" ? { chunks } : {}) };
    } else segments.push(type === "text" && answer ? { type, key: `${type}:${seq}`, text, chunks: [{ seq, length: text.length }] } : { type, key: `${type}:${seq}`, text });
  };
  for (const event of turnEvents) {
    // Snapshot text can be folded into an earlier slot; sequence numbers
    // preserve whether real activity happened after the latest backoff.
    if (["agent_message_chunk", "agent_thought_chunk", "command_output", "tool_call", "plan_updated", "approval_requested", "protocol_error", "notice"].includes(event.event.type)) progressSeq = Math.max(progressSeq, event.seq);
    if (["agent_message_chunk", "agent_thought_chunk", "command_output", "tool_call", "plan_updated", "approval_requested"].includes(event.event.type)) workSeq = Math.max(workSeq, event.seq);
    switch (event.event.type) {
      case "agent_message_chunk":
        assistantText += event.event.text;
        appendText("text", event.event.text, event.seq, true);
        break;
      case "command_output":
        assistantText += event.event.text;
        commandOutput = true;
        appendText("text", event.event.text, event.seq);
        break;
      case "agent_thought_chunk":
        thoughtText += event.event.text;
        appendText("thought", event.event.text, event.seq);
        break;
      case "tool_call": {
        sawToolCall = true;
        const { tool_call_id: id, title, status, kind, detail } = event.event;
        const index = toolSegments.get(id);
        const previous = index === undefined ? undefined : segments[index];
        // A later event without a kind or a detail means "unchanged": the
        // turn-end sweep that fails a still-running tool repeats neither.
        const tool: ToolActivity = previous?.type === "tool"
          ? { id, title, status, kind: kind ?? previous.tool.kind, detail: detail ?? previous.tool.detail }
          : { id, title, status, kind, detail };
        if (index === undefined) {
          toolSegments.set(id, segments.length);
          segments.push({ type: "tool", key: `tool:${id}`, tool });
        } else {
          segments[index] = { type: "tool", key: `tool:${id}`, tool };
        }
        break;
      }
      case "plan_updated": {
        // One plan per turn, where it first appeared, showing its latest state.
        const previous = planSegment === undefined ? undefined : segments[planSegment];
        const key = previous?.key ?? `plan:${event.seq}`;
        const plan: TurnSegment = { type: "plan", key, entries: event.event.entries, explanation: event.event.explanation };
        if (planSegment === undefined) {
          planSegment = segments.length;
          segments.push(plan);
        } else {
          segments[planSegment] = plan;
        }
        break;
      }
      case "notice":
        segments.push({ type: "notice", key: `notice:${event.seq}`, level: event.event.level, text: event.event.text });
        break;
      case "turn_diff_updated":
        if (event.event.diff !== undefined) diff = event.event.diff;
        break;
      case "turn_timing":
        timing = { startedAtUnixMs: event.event.started_at_unix_ms, elapsedMs: event.event.elapsed_ms };
        break;
      case "turn_model_selected":
        modelForTurn = event.event.modelForTurn;
        break;
      case "turn_steered":
        steeredPrompts.push(event.event.prompt);
        steeredSkills.push(event.event.skill);
        segments.push({ type: "steered", key: `steered:${event.seq}`, prompt: event.event.prompt, skill: event.event.skill, ...(event.event.attachments?.length ? { attachments: event.event.attachments } : {}), ...(event.event.mentions?.length ? { mentions: event.event.mentions } : {}) });
        break;
      case "turn_retry_scheduled":
        if (event.seq > retrySeq) { retry = event.event; retrySeq = event.seq; }
        break;
      case "turn_completed":
        terminalStatus = event.event.status;
        terminalStopReason = event.event.stop_reason;
        terminalFailed = event.event.status === "failed";
        break;
      case "agent_exited":
        // Its Agent ended without ending the turn: nothing more comes for it,
        // and it reads as failed for that reason rather than as waiting.
        if (terminalStatus === undefined) {
          terminalStatus = "failed";
          terminalStopReason = "agent_exited";
          terminalFailed = true;
        }
        break;
      case "protocol_error":
        // Last one wins, as the reversed `find` it replaces did.
        protocolErrorMessage = event.event.message;
        protocolErrorSeq = event.seq;
        break;
      default:
        break;
    }
  }
  const recovered = protocolErrorMessage !== undefined && workSeq > protocolErrorSeq;
  // A `!` command's own row says how it ended -- its exit code and output, or
  // why it could not run -- so its turn's reason is no error of its own.
  const shellEnding = terminalStopReason !== undefined && SHELL_ENDINGS.has(terminalStopReason);
  const errorMessage = (recovered ? undefined : protocolErrorMessage) ?? (terminalFailed && !shellEnding ? terminalStopReason : undefined);
  return {
    ...turn,
    ...(retry && retrySeq > progressSeq && !terminalStatus ? { retry } : {}),
    steeredPrompts,
    steeredSkills,
    segments,
    diff,
    timing,
    ...(modelForTurn ? { modelForTurn } : {}),
    assistantText,
    thoughtText,
    commandOutput,
    producedNothing:
      terminalStatus === "completed" &&
      !errorMessage &&
      assistantText === "" &&
      thoughtText === "" &&
      !commandOutput &&
      !sawToolCall &&
      !diff?.text,
    terminalStatus,
    ...(terminalStopReason === "service_interrupted" ? { interrupted: true } : {}),
    ...(shellEnding ? { synchordShell: true } : {}),
    errorMessage,
    actionableError: errorMessage ? classifyAgentError(errorMessage) : undefined,
  };
}

export function conversationTurnsFromEvents(events: SessionEvent[]): ConversationTurn[] {
  const turns: ConversationTurn[] = [];
  for (const event of events) {
    if (event.event.type !== "turn_started" || !event.turnId) continue;
    turns.push({ turnId: event.turnId, prompt: event.event.prompt, attachments: event.event.attachments, ...(event.event.mentions?.length ? { mentions: event.event.mentions } : {}), ...(event.event.skill ? { skill: event.event.skill } : {}), ...(event.event.origin ? { origin: event.event.origin } : {}) });
  }
  return turns;
}

export async function readAllSessionEvents(
  sessionId: string,
  readPage: (afterSeq: number) => Promise<{ events: SessionEvent[]; hasMore: boolean }>,
): Promise<SessionEvent[]> {
  const events: SessionEvent[] = [];
  let afterSeq = 0;
  for (;;) {
    const page = await readPage(afterSeq);
    events.push(...page.events);
    if (!page.hasMore) return compactCommandEvents(events);
    const last = page.events.at(-1);
    if (!last || last.seq <= afterSeq) {
      throw new Error("event replay reported more data without returning progress");
    }
    afterSeq = last.seq;
  }
}

export function mergeSessionEvents(replayed: SessionEvent[], live: SessionEvent[]): SessionEvent[] {
  const bySequence = new Map<number, SessionEvent>();
  for (const event of replayed) bySequence.set(event.seq, event);
  for (const event of live) bySequence.set(event.seq, event);
  return compactCommandEvents([...bySequence.values()].sort((left, right) => left.seq - right.seq));
}

/** Keep a command's original timeline position and latest bounded output.
 * Sequence tracking happens before this presentation projection. Repeated
 * live snapshots must not accumulate megabytes of old output in the window.
 */
export function appendSessionEvent(events: SessionEvent[], incoming: SessionEvent): SessionEvent[] {
  if (incoming.event.type === "turn_diff_updated" && incoming.event.diff !== undefined) {
    return [...events.filter((event) => event.event.type !== "turn_diff_updated"
      || event.sessionId !== incoming.sessionId || event.turnId !== incoming.turnId), incoming];
  }
  if (incoming.event.type !== "tool_call") return [...events, incoming];
  const call = incoming.event;
  const sameTool = (event: SessionEvent) => event.sessionId === incoming.sessionId
    && event.turnId === incoming.turnId && event.event.type === "tool_call"
    && event.event.tool_call_id === call.tool_call_id;
  let previous: SessionEvent | undefined;
  for (let index = events.length - 1; index >= 0; index -= 1) {
    if (sameTool(events[index])) { previous = events[index]; break; }
  }
  if (previous?.event.type !== "tool_call"
    || (call.detail?.type !== "command" && previous.event.detail?.type !== "command")) {
    return [...events, incoming];
  }
  let keptStart = false;
  const compacted: SessionEvent[] = [];
  for (const event of events) {
    if (!sameTool(event)) compacted.push(event);
    else if (!keptStart && event.event.type === "tool_call") {
      compacted.push({ ...event, event: { ...event.event, detail: undefined } });
      keptStart = true;
    }
  }
  return [...compacted, { ...incoming, event: {
    ...call, kind: call.kind ?? previous.event.kind, detail: call.detail ?? previous.event.detail,
  } }];
}

function compactCommandEvents(events: SessionEvent[]): SessionEvent[] {
  const diffs = new Map<string, number>();
  const diffKey = (event: SessionEvent) => JSON.stringify([event.sessionId, event.turnId]);
  events.forEach((event, index) => {
    if (event.event.type === "turn_diff_updated" && event.event.diff !== undefined) diffs.set(diffKey(event), index);
  });
  events = events.filter((event, index) => event.event.type !== "turn_diff_updated" || diffs.get(diffKey(event)) === index);
  const tools = new Map<string, { first: number; last: number; call: Extract<SessionEventKind, { type: "tool_call" }> }>();
  const keyFor = (event: SessionEvent) => event.event.type === "tool_call"
    ? JSON.stringify([event.sessionId, event.turnId, event.event.tool_call_id]) : undefined;
  events.forEach((event, index) => {
    const key = keyFor(event);
    if (key === undefined || event.event.type !== "tool_call") return;
    const previous = tools.get(key);
    tools.set(key, { first: previous?.first ?? index, last: index, call: {
      ...event.event, kind: event.event.kind ?? previous?.call.kind, detail: event.event.detail ?? previous?.call.detail,
    } });
  });
  return events.flatMap((event, index) => {
    const key = keyFor(event);
    const tool = key === undefined ? undefined : tools.get(key);
    if (tool?.call.detail?.type !== "command") return [event];
    if (index === tool.last) return [{ ...event, event: tool.call }];
    if (index === tool.first && event.event.type === "tool_call") return [{ ...event, event: { ...event.event, detail: undefined } }];
    return [];
  });
}
