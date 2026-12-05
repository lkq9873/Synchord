import type { TerminalProfile } from "./generated/TerminalProfile";

export interface PersistedTerminalTab { id: string; title: string; profile: TerminalProfile; }
export interface PersistedTerminalLayout { activeId?: string; splitId?: string; tabs: PersistedTerminalTab[]; }

const storageKey = "synchord.terminal.layouts.v1";
const profiles = new Set<TerminalProfile>(["default_shell", "bash", "sh", "zsh", "fish", "powershell"]);
/**
 * Task-output tabs were removed on 2026-09-24. Layouts saved before, and
 * exports that carry them, still name these presets: they stay valid so such
 * an import is accepted, and reading a layout drops those tabs.
 */
const retiredTasks = new Set(["cargo_check", "cargo_test", "cargo_clippy", "desktop_test", "desktop_build", "desktop_lint"]);

export function validTab(value: unknown): value is PersistedTerminalTab {
  if (!value || typeof value !== "object") return false;
  const tab = value as Partial<PersistedTerminalTab>;
  return typeof tab.id === "string" && /^terminal-\d+$/.test(tab.id) && typeof tab.title === "string" && tab.title.length <= 80 && profiles.has(tab.profile as TerminalProfile) && (!("task" in tab) || retiredTasks.has((tab as { task?: unknown }).task as string));
}

/** Each conversation's layout as it is read: task tabs dropped, and a layout left empty with them. */
function current(sessions: object): Record<string, PersistedTerminalLayout> {
  const result: Record<string, PersistedTerminalLayout> = {};
  for (const [sessionId, value] of Object.entries(sessions)) {
    if (!sessionId || sessionId.length > 200 || !value || typeof value !== "object") continue;
    const layout = value as Partial<PersistedTerminalLayout>;
    if (!Array.isArray(layout.tabs) || layout.tabs.length > 4 || !layout.tabs.every(validTab)) continue;
    const tabs = layout.tabs.filter((tab) => !("task" in tab));
    const ids = new Set(tabs.map((tab) => tab.id));
    if (tabs.length === 0 || ids.size !== tabs.length) continue;
    result[sessionId] = { tabs, activeId: layout.activeId && ids.has(layout.activeId) ? layout.activeId : tabs[0]?.id, splitId: layout.splitId && ids.has(layout.splitId) && layout.splitId !== layout.activeId ? layout.splitId : undefined };
  }
  return result;
}

/**
 * A valid layouts record as it is read: what desktop data carries between
 * profiles, so a retired task tab does not travel on.
 */
export function currentLayouts(value: { version: 1; sessions: object }): { version: 1; sessions: Record<string, PersistedTerminalLayout> } {
  return { version: 1, sessions: current(value.sessions) };
}

function readAll(): Record<string, PersistedTerminalLayout> {
  try {
    const raw = localStorage.getItem(storageKey);
    if (!raw || raw.length > 64 * 1024) return {};
    const parsed = JSON.parse(raw) as { version?: unknown; sessions?: unknown };
    if (parsed.version !== 1 || !parsed.sessions || typeof parsed.sessions !== "object") return {};
    return current(parsed.sessions);
  } catch { return {}; }
}

export function readTerminalLayout(sessionId: string): PersistedTerminalLayout | undefined { return readAll()[sessionId]; }

export function writeTerminalLayout(sessionId: string, layout: PersistedTerminalLayout) {
  if (!sessionId) return;
  const all = readAll();
  if (layout.tabs.length === 0) delete all[sessionId]; else all[sessionId] = { ...layout, tabs: layout.tabs.slice(0, 4) };
  const bounded = Object.fromEntries(Object.entries(all).slice(-64));
  const serialized = JSON.stringify({ version: 1, sessions: bounded });
  if (serialized.length <= 64 * 1024) localStorage.setItem(storageKey, serialized);
}
