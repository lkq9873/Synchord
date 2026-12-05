import type { AgentKind } from "./generated/AgentKind";
import type { SessionCommand } from "./generated/SessionCommand";

const KEY = "synchord.agentCommands.v1";

/**
 * The commands an Agent's conversation listed, the last time one was open in
 * this window, kept per Agent on this computer. Settings → Agent draws an
 * Agent's page from them when none of its conversations is open: an Agent
 * reports its commands only from a running conversation, and which pages it
 * has (its own settings, permission rules, memory, import...) are named by
 * those commands, not by the Agent's name. A newly added Agent's page fills
 * in once one of its conversations has been open.
 *
 * What a command is called and does is kept; its argument hint is not.
 */
type Kept = Partial<Record<AgentKind, SessionCommand[]>>;

function read(): Kept {
  try {
    const raw = globalThis.localStorage?.getItem(KEY);
    const parsed: unknown = raw ? JSON.parse(raw) : undefined;
    return parsed && typeof parsed === "object" && !Array.isArray(parsed) ? parsed as Kept : {};
  } catch {
    return {};
  }
}

const valid = (command: unknown): command is SessionCommand => {
  const each = command as Partial<SessionCommand> | null;
  return Boolean(each && typeof each.name === "string" && Array.isArray(each.aliases)
    && each.action && typeof each.action === "object" && typeof (each.action as { type?: unknown }).type === "string");
};

/** What each Agent's conversations listed when one was last open; an Agent never seen is absent. */
export function rememberedAgentCommands(): Kept {
  const kept = read();
  return Object.fromEntries(Object.entries(kept)
    .filter(([, commands]) => Array.isArray(commands))
    .map(([agent, commands]) => [agent, (commands as unknown[]).filter(valid)])) as Kept;
}

/** Keeps what a conversation of `agent` lists now; an empty list (one still starting) keeps the last. */
export function rememberAgentCommands(agent: AgentKind, commands: readonly SessionCommand[]): void {
  if (commands.length === 0) return;
  const next = commands.map(({ name, description, aliases, action }) => ({ name, description, aliases, action }));
  const kept = read();
  if (JSON.stringify(kept[agent]) === JSON.stringify(next)) return;
  try {
    globalThis.localStorage?.setItem(KEY, JSON.stringify({ ...kept, [agent]: next }));
  } catch {
    // Storage full or refused: the page asks for a conversation instead.
  }
}
