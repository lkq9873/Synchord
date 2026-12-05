import { beforeEach, describe, expect, it, vi } from "vitest";
import { readTerminalLayout, validTab, writeTerminalLayout } from "./terminalLayouts";

describe("terminalLayouts", () => {
  const values = new Map<string, string>();
  beforeEach(() => {
    values.clear();
    vi.stubGlobal("localStorage", { getItem: (key: string) => values.get(key) ?? null, setItem: (key: string, value: string) => values.set(key, value) });
  });
  it("persists descriptors without claiming a live process", () => {
    writeTerminalLayout("session-1", { activeId: "terminal-1", splitId: "terminal-2", tabs: [{ id: "terminal-1", title: "Bash", profile: "bash" }, { id: "terminal-2", title: "Terminal 2", profile: "default_shell" }] });
    expect(readTerminalLayout("session-1")).toEqual({ activeId: "terminal-1", splitId: "terminal-2", tabs: [{ id: "terminal-1", title: "Bash", profile: "bash" }, { id: "terminal-2", title: "Terminal 2", profile: "default_shell" }] });
    expect(values.values().next().value).not.toContain("output");
  });
  it("drops the task-output tabs older layouts saved and keeps the rest", () => {
    values.set("synchord.terminal.layouts.v1", JSON.stringify({ version: 1, sessions: {
      mixed: { activeId: "terminal-2", tabs: [{ id: "terminal-1", title: "Bash", profile: "bash" }, { id: "terminal-2", title: "Cargo test", profile: "default_shell", task: "cargo_test" }] },
      tasks: { tabs: [{ id: "terminal-1", title: "Cargo check", profile: "default_shell", task: "cargo_check" }] },
    } }));
    expect(readTerminalLayout("mixed")).toEqual({ activeId: "terminal-1", splitId: undefined, tabs: [{ id: "terminal-1", title: "Bash", profile: "bash" }] });
    expect(readTerminalLayout("tasks")).toBeUndefined();
    // Exports made before carry them, and stay importable.
    expect(validTab({ id: "terminal-2", title: "Cargo test", profile: "default_shell", task: "cargo_test" })).toBe(true);
    expect(validTab({ id: "terminal-2", title: "x", profile: "default_shell", task: "rm_rf" })).toBe(false);
  });
  it("rejects unknown profiles and oversized documents", () => {
    values.set("synchord.terminal.layouts.v1", JSON.stringify({ version: 1, sessions: { bad: { tabs: [{ id: "terminal-1", title: "x", profile: "cmd.exe" }] } } }));
    expect(readTerminalLayout("bad")).toBeUndefined();
    values.set("synchord.terminal.layouts.v1", "x".repeat(64 * 1024 + 1));
    expect(readTerminalLayout("bad")).toBeUndefined();
  });
});
