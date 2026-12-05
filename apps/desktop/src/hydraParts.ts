/**
 * A block lead's `hydra` block as the desktop shows it: the parts the
 * lead asks its members for, read as the service reads them while the reply
 * streams, so each part can show the member that took it.
 */
import type { AgentKind } from "./generated/AgentKind";
import type { TeamHead } from "./generated/TeamHead";

/** One part a hydra block asks for. */
export interface HydraEntry {
  member?: string;
  agent?: string;
  title?: string;
  brief?: string;
  /** Not an object of `{member, title, brief}`, or not JSON. */
  invalid?: true;
}

export interface HydraBlockEntries {
  /** Whether the block begins as a list of parts does; if not, it is plain text. */
  holdsEntries: boolean;
  entries: HydraEntry[];
  /** A part begun but not yet whole: being written, or cut off. */
  unfinished: boolean;
}

/** The parts in one hydra block's body so far, whole ones only. */
export function hydraEntries(body: string): HydraBlockEntries {
  const entries: HydraEntry[] = [];
  const start = skip(body, 0, false);
  const first = body[start];
  if (first === undefined) return { holdsEntries: true, entries, unfinished: false };
  if (first === "{") {
    const end = valueEnd(body, start);
    if (end === undefined) return { holdsEntries: true, entries, unfinished: true };
    return { holdsEntries: true, entries: [entry(body.slice(start, end))], unfinished: false };
  }
  if (first !== "[") return { holdsEntries: false, entries, unfinished: false };
  let at = start + 1;
  for (;;) {
    at = skip(body, at, true);
    const next = body[at];
    if (next === undefined || next === "]") return { holdsEntries: true, entries, unfinished: false };
    const end = valueEnd(body, at);
    if (end === undefined) return { holdsEntries: true, entries, unfinished: true };
    entries.push(entry(body.slice(at, end)));
    at = end;
  }
}

function skip(text: string, from: number, commas: boolean): number {
  let at = from;
  while (at < text.length && (/\s/.test(text[at]) || (commas && text[at] === ","))) at += 1;
  return at;
}

/**
 * Where the JSON value that begins at `start` ends, once it has: an object or
 * array at its closing bracket, a string at its closing quote, anything else
 * at the separator after it. Brackets and quotes inside strings do not count.
 */
function valueEnd(text: string, start: number): number | undefined {
  let depth = 0;
  let inString = false;
  let escaped = false;
  for (let at = start; at < text.length; at += 1) {
    const char = text[at];
    if (inString) {
      if (escaped) escaped = false;
      else if (char === "\\") escaped = true;
      else if (char === "\"") {
        inString = false;
        if (depth === 0) return at + 1;
      }
      continue;
    }
    if (char === "\"") inString = true;
    else if (char === "{" || char === "[") depth += 1;
    else if (char === "}" || char === "]") {
      if (depth === 0) return at;
      depth -= 1;
      if (depth === 0) return at + 1;
    } else if (char === "," && depth === 0) return at;
    else if (depth === 0 && at > start && /\s/.test(char)) return at;
  }
  return undefined;
}

function entry(text: string): HydraEntry {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return { invalid: true };
  }
  if (!value || typeof value !== "object" || Array.isArray(value)) return { invalid: true };
  const record = value as Record<string, unknown>;
  const field = (...keys: string[]) => {
    for (const key of keys) {
      const found = record[key];
      if (typeof found === "string" && found.trim()) return found.trim();
    }
    return undefined;
  };
  const read: HydraEntry = {};
  const member = field("member");
  const agent = field("agent");
  const title = field("title", "task");
  const brief = field("brief", "prompt");
  if (member) read.member = member;
  if (agent) read.agent = agent;
  if (title) read.title = title;
  if (brief) read.brief = brief;
  return read;
}

const MAX_TITLE_CHARS = 80;

/**
 * The title the service gives the member's conversation: the part's title,
 * else its brief's first line, on one line of at most 80 characters.
 */
export function partTitle(part: Pick<HydraEntry, "title" | "brief">): string {
  const source = part.title?.trim() || (part.brief ?? "").split("\n")[0].trim();
  const line = source.split(/\s+/).filter(Boolean).join(" ");
  const chars = [...line];
  return chars.length <= MAX_TITLE_CHARS ? line : `${chars.slice(0, MAX_TITLE_CHARS - 1).join("")}…`;
}

const AGENT_NAMES: Record<AgentKind, string> = { codex: "Codex", claude: "Claude Code", grok: "Grok Build", muse: "Muse Code", antigravity: "Antigravity" };

/** An Agent as a lead may name it: by id or by name. */
function agentId(named: string | undefined): AgentKind | undefined {
  if (!named) return undefined;
  const lowered = named.toLowerCase();
  return (Object.keys(AGENT_NAMES) as AgentKind[]).find((id) => id === lowered || AGENT_NAMES[id].toLowerCase() === lowered);
}

/**
 * The member that took each part, among those the lead's turn started: the
 * first one not yet matched with the part's title, and its member or Agent.
 * A part no member took has none.
 */
export function membersForParts(parts: readonly HydraEntry[], heads: readonly TeamHead[]): (TeamHead | undefined)[] {
  const remaining = [...heads].sort((left, right) => left.startedAtUnixMs - right.startedAtUnixMs);
  return parts.map((part) => {
    if (part.invalid) return undefined;
    const title = partTitle(part);
    const agent = agentId(part.agent);
    const index = remaining.findIndex((head) => head.title === title
      && (part.member ? head.member?.toLowerCase() === part.member.toLowerCase() : agent === undefined || head.agent === agent));
    return index < 0 ? undefined : remaining.splice(index, 1)[0];
  });
}
