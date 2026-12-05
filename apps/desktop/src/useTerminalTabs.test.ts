import { describe, expect, it } from "vitest";

import { closeTerminalTabState, terminalTabLabels, type TerminalTab } from "./useTerminalTabs";

const tabs: TerminalTab[] = [
  { id: "terminal-1", title: "One", profile: "bash" },
  { id: "terminal-2", title: "Two", profile: "bash" },
  { id: "terminal-3", title: "Three", profile: "bash" },
];

describe("terminal tab ownership", () => {
  it("selects the adjacent tab and clears a removed split", () => {
    expect(closeTerminalTabState({ tabs, activeId: "terminal-2", splitId: "terminal-2", serial: 4 }, "terminal-2")).toEqual({ tabs: [tabs[0], tabs[2]], activeId: "terminal-3", splitId: undefined, serial: 4 });
  });

  it("leaves state untouched for an unknown tab", () => {
    const state = { tabs, activeId: "terminal-1", serial: 4 };
    expect(closeTerminalTabState(state, "missing")).toBe(state);
  });
});

describe("terminal tab names", () => {
  it("names a tab by its shell, numbering shells that repeat and tabs not named yet", () => {
    const named = (titles: string[]) => titles.map((title, index) => ({ id: `terminal-${index + 1}`, title, profile: "bash" as const }));
    expect(terminalTabLabels(named(["Bash", "Shell", "Shell"]), "Terminal")).toEqual(["Bash", "Shell 1", "Shell 2"]);
    // Unnamed, and the untranslated name tabs were first given.
    expect(terminalTabLabels(named(["", "Terminal 3", "Zsh"]), "终端")).toEqual(["终端 1", "终端 2", "Zsh"]);
  });
});
