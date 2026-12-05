import type { AgentEnvironment } from "./desktopHostContract";

/**
 * What each side last held, Windows and WSL. Their
 * services keep their projects and conversations apart, so the side not
 * running is known only by what it showed when it last ran: the sidebar of
 * a side with nothing yet says the other's are still there.
 */
export interface SideCounts {
  projects: number;
  conversations: number;
}

const KEY = "synchord.environmentCounts";

function count(value: unknown): number | undefined {
  return typeof value === "number" && Number.isInteger(value) && value >= 0 && value <= 1_000_000 ? value : undefined;
}

function readAll(): Partial<Record<AgentEnvironment, SideCounts>> {
  try {
    const saved: unknown = JSON.parse(globalThis.localStorage?.getItem(KEY) ?? "{}");
    const result: Partial<Record<AgentEnvironment, SideCounts>> = {};
    for (const side of ["wsl", "windows"] as const) {
      const entry = saved && typeof saved === "object" ? (saved as Record<string, unknown>)[side] : undefined;
      if (!entry || typeof entry !== "object") continue;
      const projects = count((entry as Record<string, unknown>).projects);
      const conversations = count((entry as Record<string, unknown>).conversations);
      if (projects !== undefined && conversations !== undefined) result[side] = { projects, conversations };
    }
    return result;
  } catch {
    return {};
  }
}

export function rememberSideCounts(side: AgentEnvironment, counts: SideCounts): void {
  const all = readAll();
  const known = all[side];
  if (known && known.projects === counts.projects && known.conversations === counts.conversations) return;
  try {
    globalThis.localStorage?.setItem(KEY, JSON.stringify({ ...all, [side]: counts }));
  } catch {
    // A convenience: without storage the sidebar simply says nothing of the other side.
  }
}

export function sideCounts(side: AgentEnvironment): SideCounts | undefined {
  return readAll()[side];
}
