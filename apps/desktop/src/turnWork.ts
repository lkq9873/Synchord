import type { ToolCallStatus } from "./generated/ToolCallStatus";
import type { ToolKind } from "./generated/ToolKind";
import type { ToolActivity, TurnSegment } from "./sessionHydration";

type ToolSegment = Extract<TurnSegment, { type: "tool" }>;
type ThoughtSegment = Extract<TurnSegment, { type: "thought" }>;
export type WorkItem = ToolSegment | ThoughtSegment;
export type WorkSegment = { type: "work"; key: string; items: WorkItem[] };

/** The kinds a run's summary counts, in the order it names them. */
export const COUNTED_KINDS: ToolKind[] = ["read", "search", "execute", "edit", "fetch", "mcp", "agent", "other"];

/** A row that shows something itself -- a picture, a document, a reviewer's
 *  verdict -- stays in the open; the rest of an Agent's steps fold. */
function foldable(tool: ToolActivity): boolean {
  const shown = tool.detail?.type;
  return shown !== "auto_review" && shown !== "generated_media" && shown !== "artifact";
}

/**
 * An Agent's steps are folded into runs (a row for each
 * command is long; as Claude Code's desktop does). A run is the steps that
 * follow one thing the Agent said or thought: prose, a plan and a notice keep
 * their place and end a run, so does a row that shows something itself, and
 * thinking that comes after steps begins the next run, whose row its first
 * words then caption. Codex and Claude Code speak as they work; Antigravity
 * and Muse Code only think, and with their thinking folded in a whole turn
 * was one row for minutes. What the person sent into
 * the turn ends a run too. Empty prose and thinking draw nothing and end
 * nothing. The same on the desktop and in the Android
 * app, for every Agent.
 */
export function groupWork(segments: TurnSegment[]): (TurnSegment | WorkSegment)[] {
  const result: (TurnSegment | WorkSegment)[] = [];
  for (const segment of segments) {
    if ((segment.type === "text" || segment.type === "thought") && !segment.text.trim()) continue;
    if (segment.type === "thought" || (segment.type === "tool" && foldable(segment.tool))) {
      const previous = result.at(-1);
      const begins = segment.type === "thought" && previous?.type === "work" && previous.items.some((item) => item.type === "tool");
      if (previous?.type === "work" && !begins) previous.items.push(segment);
      else result.push({ type: "work", key: segment.key, items: [segment] });
    } else result.push(segment);
  }
  return result;
}

/** A caption no longer than a row can show a part of; the whole thought opens with the row. */
const CAPTION_LIMIT = 200;

/**
 * What a thought says first, as plain words: its first line with text,
 * without Markdown's heading, list and emphasis marks. The Agent's own words
 * in its own language; nothing is summarised or translated.
 */
export function thoughtCaption(text: string): string | undefined {
  for (const line of text.split("\n")) {
    const plain = plainLine(line);
    if (!plain) continue;
    return plain.length > CAPTION_LIMIT ? `${plain.slice(0, CAPTION_LIMIT - 1).trimEnd()}…` : plain;
  }
  return undefined;
}

/**
 * A thought's own heading, as Codex begins each of its summaries
 * ("**Checking the build**"): its first line with text, when that line is a
 * heading or bold words alone.
 */
export function thoughtHeading(text: string): string | undefined {
  const first = text.split("\n").find((line) => line.trim())?.trim();
  if (!first) return undefined;
  const words = (/^\*\*(.+)\*\*$/.exec(first) ?? /^__(.+)__$/.exec(first) ?? /^#{1,6}\s+(.+)$/.exec(first))?.[1]?.trim();
  return words || undefined;
}

const BOLD_LINE = /^\s*(\*\*|__)(?!\s)(.+?)\1\s*$/;

/**
 * A thought as it reads opened, its parts a paragraph each. Codex's
 * summaries that are headings alone ("**Checking the build**", one per
 * reasoning item) read as plain lines: a column of bold words said nothing
 * more than plain ones.
 */
export function thoughtText(texts: readonly string[]): string {
  const said = texts.map((text) => text.trim()).filter(Boolean);
  const lines = said.flatMap((text) => text.split("\n")).filter((line) => line.trim());
  if (lines.length > 0 && lines.every((line) => BOLD_LINE.test(line))) {
    return lines.map((line) => BOLD_LINE.exec(line)![2].trim()).join("\n\n");
  }
  return said.join("\n\n");
}

/** A thought's lines with text, as plain words: a preview of a few lines. */
export function thoughtLines(text: string): string {
  return text.split("\n").map(plainLine).filter(Boolean).join("\n");
}

function plainLine(line: string): string {
  return line.trim().replace(/^(#{1,6}|[-*+>]|\d+[.)])\s+/, "").replace(/\*\*|`/g, "").replace(/^[*_]+|[*_]+$/g, "").trim();
}

/**
 * A run as its one row says it. One step with no thinking before it, or
 * thinking alone, is not folded: it is its own row. A run that began with
 * thinking is captioned by it. While a step is at work the row names that
 * step; once all are done it is what was done, by kind, with those that
 * failed or stopped.
 */
export function summarizeWork(items: WorkItem[]) {
  const tools = items.flatMap((item) => item.type === "tool" ? [item.tool] : []);
  const failed = tools.filter((tool) => tool.status === "failed").length;
  const cancelled = tools.filter((tool) => tool.status === "cancelled").length;
  // A step waiting its turn is not the one at work: the row stays the summary.
  const current = tools.findLast((tool) => tool.status === "in_progress");
  const status: ToolCallStatus = current ? "in_progress" : tools.some((tool) => tool.status === "pending") ? "pending"
    : failed ? "failed" : cancelled ? "cancelled" : "completed";
  const counts = Object.fromEntries(COUNTED_KINDS.map((kind) => [kind, tools.filter((tool) => (tool.kind ?? "other") === kind).length])) as Record<ToolKind, number>;
  const kinds = COUNTED_KINDS.filter((kind) => counts[kind] > 0);
  const caption = tools.length > 0 && items[0]?.type === "thought" ? thoughtCaption(items[0].text) : undefined;
  return { tools, folded: tools.length > 1 || caption !== undefined, caption, failed, cancelled, current, step: current ? tools.indexOf(current) + 1 : undefined, status, counts, kinds };
}

/**
 * Where a finished turn's answer begins in its last part: the run of its
 * words (and notices among them) after the last step, thought or plan; -1
 * where the turn did not end on words.
 */
/**
 * Part of a finished turn's answer: its words, its notices, and a document it
 * wrote for the person's review (Antigravity's plan), which folded away with
 * the work kept the plan and its Proceed out of sight.
 */
function answerPart(segment: TurnSegment): boolean {
  return segment.type === "text" || segment.type === "notice"
    || (segment.type === "tool" && segment.tool.detail?.type === "artifact" && Boolean(segment.tool.detail.review));
}

export function answerStart(segments: TurnSegment[]): number {
  let start = segments.length;
  while (start > 0 && answerPart(segments[start - 1])) start -= 1;
  return segments.slice(start).some((segment) => segment.type === "text") ? start : -1;
}

type SteeredSegment = Extract<TurnSegment, { type: "steered" }>;
export type SteeredPart = SteeredSegment | { type: "agent"; key: string; segments: TurnSegment[] };

/**
 * A turn's work around what the person sent into it: each of their messages
 * with the Agent's work before it, in order, and the work since the last.
 * A message that came before the Agent had done anything has no part above
 * it. With nothing sent in, the whole turn is `last`.
 */
export function splitAtSteered(segments: TurnSegment[]): { before: SteeredPart[]; last: TurnSegment[] } {
  const before: SteeredPart[] = [];
  let run: TurnSegment[] = [];
  for (const segment of segments) {
    if (segment.type !== "steered") { run.push(segment); continue; }
    if (run.length > 0) before.push({ type: "agent", key: `before:${segment.key}`, segments: run });
    before.push(segment);
    run = [];
  }
  return { before, last: run };
}

/**
 * Whether a finished turn folds what came before its answer under its
 * duration line (as GPT's desktop does;
 * the phone the same): it completed, it ended on words, and
 * something of the Agent's came before them. A turn at work, failed or
 * stopped stays open, on both screens.
 */
export function turnFolds(status: string | undefined, parts: { before: SteeredPart[]; last: TurnSegment[] }, answerFrom: number): boolean {
  return status === "completed" && answerFrom >= 0 && (answerFrom > 0 || parts.before.some((part) => part.type === "agent"));
}

/**
 * A turn that compacts the conversation: the person's /compact, or the skill
 * of that name. Every Agent runs one as a turn of its own, said as one on
 * both screens (the person stopped Grok Build's twice, taking it
 * for words sent for an answer).
 */
export function isCompactTurn(turn: { prompt: string; skill?: { name: string } }): boolean {
  return turn.skill?.name === "compact" || /^\/compact(?:\s|$)/u.test(turn.prompt.trim());
}
