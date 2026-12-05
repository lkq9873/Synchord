import { useCallback, useEffect, useRef, useState, type Dispatch, type SetStateAction } from "react";

import type { TerminalProfile } from "./generated/TerminalProfile";
import { readTerminalLayout, writeTerminalLayout } from "./terminalLayouts";

export interface TerminalTab {
  id: string;
  title: string;
  profile: TerminalProfile;
  restored?: boolean;
}

interface TerminalTabsState {
  tabs: TerminalTab[];
  activeId?: string;
  splitId?: string;
  serial: number;
}

export function closeTerminalTabState(state: TerminalTabsState, id: string): TerminalTabsState {
  const index = state.tabs.findIndex((tab) => tab.id === id);
  if (index < 0) return state;
  const tabs = state.tabs.filter((tab) => tab.id !== id);
  const replacement = tabs[Math.min(index, tabs.length - 1)];
  return {
    ...state,
    tabs,
    activeId: state.activeId === id ? replacement?.id : state.activeId,
    splitId: state.splitId === id ? undefined : state.splitId,
  };
}

/** What each tab is called: its shell's name, numbered when two share one.
 * A tab its shell has not named yet is a numbered terminal; "Terminal N" is
 * how tabs were named before that name was localized. */
export function terminalTabLabels(tabs: TerminalTab[], untitled: string): string[] {
  const names = tabs.map((tab) => tab.title && !/^Terminal \d+$/.test(tab.title) ? tab.title : untitled);
  return names.map((name, index) => name !== untitled && names.filter((other) => other === name).length < 2
    ? name
    : `${name} ${names.slice(0, index + 1).filter((other) => other === name).length}`);
}

export function useTerminalTabs(sessionId: string | undefined, onEmpty: () => void, onOpened: () => void): {
  tabs: TerminalTab[];
  activeId?: string;
  splitId?: string;
  setActiveId: Dispatch<SetStateAction<string | undefined>>;
  setSplitId: Dispatch<SetStateAction<string | undefined>>;
  add: (profile: TerminalProfile) => void;
  close: (id: string) => void;
  rename: (id: string, title: string) => void;
  reset: () => void;
} {
  const [state, setState] = useState<TerminalTabsState>({ tabs: [], serial: 1 });
  const hydratedSessionRef = useRef<string | undefined>(undefined);
  const hydratingRef = useRef(false);

  useEffect(() => {
    if (!sessionId || hydratedSessionRef.current === sessionId) return;
    const restored = readTerminalLayout(sessionId);
    const serials = restored?.tabs.map((tab) => Number(tab.id.slice("terminal-".length))).filter(Number.isFinite) ?? [];
    hydratingRef.current = true;
    setState({ tabs: restored?.tabs.map((tab) => ({ ...tab, restored: true })) ?? [], activeId: restored?.activeId, splitId: restored?.splitId, serial: Math.max(0, ...serials) + 1 });
    hydratedSessionRef.current = sessionId;
  }, [sessionId]);

  useEffect(() => {
    if (!sessionId || hydratedSessionRef.current !== sessionId) return;
    if (hydratingRef.current) { hydratingRef.current = false; return; }
    writeTerminalLayout(sessionId, { activeId: state.activeId, splitId: state.splitId, tabs: state.tabs.map(({ id, title, profile }) => ({ id, title, profile })) });
  }, [sessionId, state]);

  useEffect(() => {
    if (state.splitId && (!state.tabs.some((tab) => tab.id === state.splitId) || state.splitId === state.activeId)) {
      setState((current) => ({ ...current, splitId: undefined }));
    }
  }, [state.activeId, state.splitId, state.tabs]);

  const reset = useCallback(() => {
    hydratedSessionRef.current = undefined;
    hydratingRef.current = false;
    setState({ tabs: [], serial: 1 });
  }, []);

  return {
    tabs: state.tabs,
    activeId: state.activeId,
    splitId: state.splitId,
    setActiveId: (value) => setState((current) => ({ ...current, activeId: typeof value === "function" ? value(current.activeId) : value })),
    setSplitId: (value) => setState((current) => ({ ...current, splitId: typeof value === "function" ? value(current.splitId) : value })),
    add: (profile) => {
      if (!sessionId) return;
      setState((current) => {
        if (current.tabs.length >= 4) return current;
        const tab: TerminalTab = { id: `terminal-${current.serial}`, title: "", profile, restored: false };
        return { ...current, tabs: [...current.tabs, tab], activeId: tab.id, serial: current.serial + 1 };
      });
      onOpened();
    },
    close: (id) => {
      const next = closeTerminalTabState(state, id);
      if (next === state) return;
      setState(next);
      if (next.tabs.length === 0) onEmpty();
    },
    rename: (id, title) => setState((current) => ({ ...current, tabs: current.tabs.map((tab) => tab.id === id ? { ...tab, title } : tab) })),
    reset,
  };
}
