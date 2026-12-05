// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

import { AgentPicker } from "./AgentIdentity";
import { StartAgentChoices, chosenAgent } from "./StartAgent";
import type { StartSetting } from "./StartSettings";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { SessionConfigOption } from "./generated/SessionConfigOption";

afterEach(cleanup);

/** Claude Code's agents as its catalog answered on 2026-10-25, two of them. */
const agents: SessionConfigOption = {
  id: "agent_variant", name: "Agent", category: "behavior", currentValue: "", changeBehavior: "new_session",
  choices: [
    { value: "", name: "Default", description: "Use Claude Code's configured agent." },
    { value: "Explore", name: "Explore", description: "Fast read-only search agent for locating code. Use it to find files by pattern, grep for symbols or keywords, or answer \"where is X defined\"." },
  ],
};
const codex: AgentDescriptor = { id: "codex", name: "Codex", available: true, capabilities: [], models: [], reasoningEfforts: [] };
const claude: AgentDescriptor = { id: "claude", name: "Claude Code", available: true, capabilities: [], models: [], reasoningEfforts: [] };

/** The start page's Agent menu on Claude Code, its agent a row beside it. */
function Menu({ option, loading = false, error, onChoose = vi.fn(), onRetry = vi.fn() }: {
  option?: SessionConfigOption;
  loading?: boolean;
  error?: string;
  onChoose?: (value: string) => void;
  onRetry?: () => void;
}) {
  const named = option && chosenAgent([option])?.name;
  const settings: StartSetting[] = [{ id: "agent_variant", name: "Agent", value: loading ? "Reading…" : error ? "Could not read" : named ?? "Default", tag: named,
    render: (_done, chosen) => <StartAgentChoices agentName="Claude Code" error={error} loading={loading} onChoose={(value) => { onChoose(value); chosen(); }} onRetry={onRetry} option={option} /> }];
  return <AgentPicker agents={[codex, claude]} disabled={false} onSelect={vi.fn()} selected="claude" settingsOf={(agent) => agent === "claude" ? settings : undefined} />;
}
const row = () => document.querySelector<HTMLButtonElement>('.agent-picker-beside [data-setting="agent_variant"]')!;
const options = () => document.querySelector<HTMLElement>(".agent-picker-options");

it("says beside Claude Code while it reads, and why it could not, with a way to read again", () => {
  const { rerender } = render(<Menu loading option={undefined} />);
  fireEvent.click(screen.getByRole("button", { name: "Claude Code" }));
  expect(row().textContent).toBe("AgentReading…");
  fireEvent.click(row());
  expect(within(options()!).getByText("Reading…")).toBeTruthy();
  expect(screen.queryByRole("listbox", { name: "Claude Code's agent" })).toBeNull();
  const onRetry = vi.fn();
  rerender(<Menu error="Claude Code's agents and output styles could not be read (timed out)." onRetry={onRetry} option={undefined} />);
  expect(row().textContent).toBe("AgentCould not read");
  expect(screen.getByRole("alert").textContent).toContain("could not be read");
  fireEvent.click(screen.getByRole("button", { name: "Read again" }));
  expect(onRetry).toHaveBeenCalledOnce();
  // The menu stays open to show what reading again finds.
  expect(screen.getByRole("listbox", { name: "Agent" })).toBeTruthy();
  expect(options()).not.toBeNull();
});

/** The list is one line each; the whole of an agent's description is the row's title. */
it("lists Claude Code's agents beside its row a line each, and leaves the menu open on the row after a choice", () => {
  const onChoose = vi.fn();
  render(<Menu onChoose={onChoose} option={agents} />);
  fireEvent.click(screen.getByRole("button", { name: "Claude Code" }));
  expect(screen.getByText("Chosen before it starts")).toBeTruthy();
  expect(row().textContent).toBe("AgentDefault");
  fireEvent.click(row());
  const panel = screen.getByRole("listbox", { name: "Claude Code's agent" });
  expect(within(panel).getByRole("option", { name: "Default agent", selected: true })).toBeTruthy();
  const explore = within(panel).getByRole("option", { name: "Explore" });
  expect(explore.title).toBe(`Explore\n${agents.choices[1].description}`);
  expect(explore.querySelector("small")).toBeNull();
  fireEvent.click(explore);
  expect(onChoose).toHaveBeenCalledWith("Explore");
  expect(options()).toBeNull();
  expect(screen.getByRole("listbox", { name: "Agent" })).toBeTruthy();
  expect(document.activeElement).toBe(row());
});

it("names only the Agent on the button, a chosen agent said in its row", () => {
  render(<Menu option={{ ...agents, currentValue: "Explore" }} />);
  const trigger = screen.getByRole("button", { name: "Claude Code" });
  expect(trigger.textContent).toBe("Claude Code");
  fireEvent.click(trigger);
  expect(row().textContent).toBe("AgentExplore");
  expect(row().querySelector(".model-menu-value.changed")).toBeTruthy();
  expect(chosenAgent([agents])).toBeUndefined();
  expect(chosenAgent([{ ...agents, currentValue: "Explore" }])?.name).toBe("Explore");
});
