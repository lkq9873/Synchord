// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { AgentPicker } from "./AgentIdentity";
import type { StartSetting } from "./StartSettings";

afterEach(cleanup);
it("navigates available Agents by keyboard, skipping unavailable ones", () => {
  const onSelect = vi.fn();
  const agents = [
    { id: "codex" as const, name: "Codex", available: true, capabilities: [], models: [], reasoningEfforts: [] },
    { id: "claude" as const, name: "Claude Code", available: false, capabilities: [], models: [], reasoningEfforts: [] },
    { id: "grok" as const, name: "Grok Build", available: true, capabilities: [], models: [], reasoningEfforts: [] },
  ];
  render(<AgentPicker agents={agents} disabled={false} selected="codex" onSelect={onSelect} footer={<button type="button">Connection details</button>} />);
  const trigger = screen.getByRole("button", { name: "Codex" });
  fireEvent.click(trigger);
  expect(document.activeElement).toBe(screen.getByRole("option", { name: "Codex" }));
  fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
  expect(document.activeElement).toBe(screen.getByRole("option", { name: "Grok Build" }));
  fireEvent.click(document.activeElement!);
  expect(onSelect).toHaveBeenCalledExactlyOnceWith(agents[2]);
  expect(screen.queryByRole("listbox")).toBeNull();
  expect(document.activeElement).toBe(trigger);
  fireEvent.click(trigger);
  expect(screen.getByRole("button", { name: "Connection details" }).closest('[role="listbox"]')).toBeNull();
  fireEvent.keyDown(document.activeElement!, { key: "Escape" });
  expect(screen.queryByRole("listbox")).toBeNull();
  expect(document.activeElement).toBe(trigger);
});

/** Claude Code's start choices, two rows: its agent, then its tools. */
function claudeSettings(chosen: { agent: string }, onTools = vi.fn()): StartSetting[] {
  return [
    { id: "agent_variant", name: "Agent", value: chosen.agent, render: (_done, picked) =>
      <div aria-label="Claude Code's agent" role="listbox">
        {["Explore", "Plan"].map((name) => <button aria-selected={chosen.agent === name} key={name} onClick={() => { chosen.agent = name; picked(); }} role="option" type="button">{name}</button>)}
      </div> },
    { id: "tool_limits", name: "Tools", value: "All available", render: (done) =>
      <div aria-label="Tools" role="listbox"><button aria-selected={false} onClick={() => { done(); onTools(); }} role="option" type="button">Limit…</button></div> },
  ];
}
const agents3 = [
  { id: "codex" as const, name: "Codex", available: true, capabilities: [], models: [], reasoningEfforts: [] },
  { id: "claude" as const, name: "Claude Code", available: true, capabilities: [], models: [], reasoningEfforts: [] },
  { id: "grok" as const, name: "Grok Build", available: true, capabilities: [], models: [], reasoningEfforts: [] },
];
const panel = () => document.querySelector<HTMLElement>(".agent-picker-beside:not(.agent-picker-options)");
const options = () => document.querySelector<HTMLElement>(".agent-picker-options");
const settingRow = (id: string) => panel()?.querySelector<HTMLButtonElement>(`[data-setting="${id}"]`) ?? null;

/**
 * The selected Agent's start choices beside its row, a row each: the way there by the pointer can cross the rows
 * below it, so only resting on another row takes the panel away; the keys
 * take it away at once, go into it, into a row's options and back.
 */
it("keeps the selected Agent's panel while the pointer crosses to it, and goes into it, into a row's options and back by the keys", () => {
  vi.useFakeTimers();
  try {
    const chosen = { agent: "Plan" };
    render(<AgentPicker agents={agents3} disabled={false} selected="claude" onSelect={vi.fn()} settingsOf={(agent) => agent === "claude" ? claudeSettings(chosen) : undefined} />);
    const wait = (ms: number) => act(() => { vi.advanceTimersByTime(ms); });
    fireEvent.click(screen.getByRole("button", { name: "Claude Code" }));
    expect(panel()).not.toBeNull();
    expect(screen.getByRole("group", { name: "Claude Code starts with" })).toBe(panel());
    // A row each, its options not open until it is clicked.
    expect(settingRow("agent_variant")?.textContent).toBe("AgentPlan");
    expect(options()).toBeNull();

    // Crossing Grok Build on the way to the panel keeps it.
    fireEvent.mouseEnter(screen.getByRole("option", { name: "Grok Build" }));
    expect(panel()).not.toBeNull();
    fireEvent.mouseEnter(panel()!);
    wait(400);
    expect(panel()).not.toBeNull();
    // Resting on another row takes it away; Claude Code's row brings it back at once.
    fireEvent.mouseEnter(screen.getByRole("option", { name: "Codex" }));
    wait(400);
    expect(panel()).toBeNull();
    fireEvent.mouseEnter(screen.getByRole("option", { name: "Claude Code" }));
    expect(panel()).not.toBeNull();

    // Into the panel on its first row, among its rows, into a row's options on its chosen one, and back.
    const claude = screen.getByRole("option", { name: "Claude Code" });
    claude.focus();
    fireEvent.keyDown(claude, { key: "ArrowRight" });
    expect(document.activeElement).toBe(settingRow("agent_variant"));
    fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
    expect(document.activeElement).toBe(settingRow("tool_limits"));
    fireEvent.keyDown(document.activeElement!, { key: "ArrowUp" });
    fireEvent.keyDown(document.activeElement!, { key: "ArrowRight" });
    expect(settingRow("agent_variant")?.getAttribute("aria-expanded")).toBe("true");
    expect(document.activeElement).toBe(screen.getByRole("option", { name: "Plan" }));
    fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
    expect(document.activeElement).toBe(screen.getByRole("option", { name: "Explore" }));
    fireEvent.keyDown(document.activeElement!, { key: "ArrowLeft" });
    expect(options()).toBeNull();
    expect(document.activeElement).toBe(settingRow("agent_variant"));
    fireEvent.keyDown(document.activeElement!, { key: "ArrowLeft" });
    expect(document.activeElement).toBe(claude);
    // The keys leave the row at once, and only an Agent with choices opens a panel.
    fireEvent.keyDown(claude, { key: "ArrowDown" });
    expect(document.activeElement).toBe(screen.getByRole("option", { name: "Grok Build" }));
    expect(panel()).toBeNull();
    fireEvent.keyDown(document.activeElement!, { key: "ArrowRight" });
    expect(panel()).toBeNull();
    fireEvent.keyDown(document.activeElement!, { key: "ArrowUp" });
    expect(panel()).not.toBeNull();

    // Escape a layer at a time: the options, then the menu.
    fireEvent.keyDown(claude, { key: "ArrowRight" });
    fireEvent.keyDown(document.activeElement!, { key: "Enter" });
    expect(document.activeElement).toBe(screen.getByRole("option", { name: "Plan" }));
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(options()).toBeNull();
    expect(panel()).not.toBeNull();
    expect(document.activeElement).toBe(settingRow("agent_variant"));
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Claude Code" }));
  } finally {
    vi.useRealTimers();
  }
});

/**
 * Several groups of choices: one chosen closes its options and leaves the
 * menu open on its row for the next; one that opens a dialog closes the menu.
 */
it("leaves the menu open on the row after a choice, and closes it for a dialog", () => {
  const chosen = { agent: "Plan" };
  const onTools = vi.fn();
  render(<AgentPicker agents={agents3} disabled={false} selected="claude" onSelect={vi.fn()} settingsOf={(agent) => agent === "claude" ? claudeSettings(chosen, onTools) : undefined} />);
  const trigger = screen.getByRole("button", { name: "Claude Code" });
  fireEvent.click(trigger);
  fireEvent.click(settingRow("agent_variant")!);
  expect(within(options()!).getByRole("listbox", { name: "Claude Code's agent" })).toBeTruthy();
  // A click on the row open closes its options.
  fireEvent.click(settingRow("agent_variant")!);
  expect(options()).toBeNull();
  fireEvent.click(settingRow("agent_variant")!);
  fireEvent.click(screen.getByRole("option", { name: "Explore" }));
  expect(chosen.agent).toBe("Explore");
  expect(options()).toBeNull();
  expect(panel()).not.toBeNull();
  expect(document.activeElement).toBe(settingRow("agent_variant"));
  // Another row's options take the place of the last one's.
  fireEvent.click(settingRow("agent_variant")!);
  fireEvent.click(settingRow("tool_limits")!);
  expect(within(options()!).getByRole("listbox", { name: "Tools" })).toBeTruthy();
  expect(settingRow("agent_variant")?.getAttribute("aria-expanded")).toBe("false");
  fireEvent.click(screen.getByRole("option", { name: "Limit…" }));
  expect(onTools).toHaveBeenCalledOnce();
  expect(screen.queryByRole("listbox")).toBeNull();
  expect(document.activeElement).toBe(trigger);
});

/**
 * Three blocks side by side are wide: where
 * there is no room on the menu's right, the panel goes to its left, and a
 * row's options further left, not back over the menu; the keys that lead
 * into them point that way.
 */
it("turns the panel and the options to the left where the right has no room", () => {
  const rect = (left: number, top: number, width: number, height: number) => ({ left, top, width, height, right: left + width, bottom: top + height, x: left, y: top, toJSON: () => ({}) }) as DOMRect;
  const measure = vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    if (this.classList.contains("new-conversation")) return rect(0, 0, 1000, 760);
    if (this.classList.contains("agent-picker")) return rect(700, 100, 120, 30);
    return rect(0, 0, 0, 0);
  });
  try {
    const chosen = { agent: "Plan" };
    render(<div className="new-conversation"><AgentPicker agents={agents3} disabled={false} selected="claude" onSelect={vi.fn()} settingsOf={(agent) => agent === "claude" ? claudeSettings(chosen) : undefined} /></div>);
    fireEvent.click(screen.getByRole("button", { name: "Claude Code" }));
    const menu = document.querySelector<HTMLElement>(".agent-picker-menu")!;
    // The menu at the button; the panel left of it (700 - 6 - 284), the options left of that (410 - 6 - 272).
    expect(menu.style.left).toBe("0px");
    expect(panel()!.style.left).toBe("-290px");
    const claude = screen.getByRole("option", { name: "Claude Code" });
    claude.focus();
    fireEvent.keyDown(claude, { key: "ArrowRight" });
    expect(document.activeElement).toBe(claude);
    fireEvent.keyDown(claude, { key: "ArrowLeft" });
    expect(document.activeElement).toBe(settingRow("agent_variant"));
    fireEvent.keyDown(document.activeElement!, { key: "ArrowLeft" });
    expect(options()!.style.left).toBe("-568px");
    expect(document.activeElement).toBe(screen.getByRole("option", { name: "Plan" }));
    fireEvent.keyDown(document.activeElement!, { key: "ArrowRight" });
    expect(options()).toBeNull();
    expect(document.activeElement).toBe(settingRow("agent_variant"));
    fireEvent.keyDown(document.activeElement!, { key: "ArrowRight" });
    expect(document.activeElement).toBe(claude);
  } finally {
    measure.mockRestore();
  }
});

/**
 * The standing acceptance of a build: the app's window in the
 * background is told of no focus, and the panel waited on the selected row's.
 */
it("opens with the selected Agent's panel though its row is never told it has focus", () => {
  const focus = vi.spyOn(HTMLElement.prototype, "focus").mockImplementation(() => undefined);
  try {
    const agents = [
      { id: "codex" as const, name: "Codex", available: true, capabilities: [], models: [], reasoningEfforts: [] },
      { id: "claude" as const, name: "Claude Code", available: true, capabilities: [], models: [], reasoningEfforts: [] },
    ];
    render(<AgentPicker agents={agents} disabled={false} selected="claude" onSelect={vi.fn()} settingsOf={(agent) => agent === "claude" ? claudeSettings({ agent: "Plan" }) : undefined} />);
    fireEvent.click(screen.getByRole("button", { name: "Claude Code" }));
    expect(screen.getByRole("group", { name: "Claude Code starts with" })).toBeTruthy();
  } finally {
    focus.mockRestore();
  }
});

/** An Agent with nothing to choose as it starts has no panel, and its row says none. */
it("has no panel beside an Agent with no start choices", () => {
  render(<AgentPicker agents={agents3} disabled={false} selected="claude" onSelect={vi.fn()} settingsOf={(agent) => agent === "claude" ? [] : undefined} />);
  fireEvent.click(screen.getByRole("button", { name: "Claude Code" }));
  expect(panel()).toBeNull();
  expect(document.querySelector(".agent-picker-beside-hint")).toBeNull();
});
