// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { ReadUsageStatsResponse } from "./generated/ReadUsageStatsResponse";
import { callAgentd, usageHomes } from "./rpc";
import { addDays, localDay } from "./usageStats";
import { UsageStatsDialog } from "./UsageStatsDialog";

vi.mock("./rpc", () => ({ callAgentd: vi.fn(), usageHomes: vi.fn() }));
afterEach(cleanup);

const descriptor = (id: AgentDescriptor["id"], name: string): AgentDescriptor => ({ id, name, available: true, capabilities: [], models: [], reasoningEfforts: [] });
const agents = [descriptor("codex", "Codex"), descriptor("claude", "Claude Code"), descriptor("antigravity", "Antigravity")];
const today = localDay(new Date());
const reply: ReadUsageStatsResponse = {
  agents: [
    { agent: "codex", source: "account", days: [{ date: today, tokens: 2_000_000 }], totals: { tokens: 9_000_000 }, models: [] },
    { agent: "claude", source: "records", sessions: 4, days: [{ date: today, tokens: 1_000_000 }],
      totals: { tokens: 1_000_000, input: 900_000, cached: 800_000, output: 100_000 },
      models: [{ model: "claude-haiku-4-5", counts: { tokens: 1_000_000, input: 900_000, cached: 800_000, output: 100_000 } }] },
    // Hidden by the user: not shown.
    { agent: "grok", source: "records", sessions: 1, days: [{ date: today, tokens: 5 }], totals: { tokens: 5, input: 4, cached: 0, output: 1, reasoning: 0 }, models: [] },
    { agent: "antigravity", source: "records", sessions: 2, days: [{ date: today, tokens: 1_000_000 }],
      totals: { tokens: 1_000_000, input: 990_000, cached: 900_000, output: 10_000, reasoning: 4_000 },
      models: [{ model: "gemini-3.8-flash", counts: { tokens: 1_000_000, input: 990_000, cached: 900_000, output: 10_000, reasoning: 4_000 } }] },
  ],
};

beforeEach(() => {
  vi.resetAllMocks();
  vi.mocked(callAgentd).mockResolvedValue(reply);
  vi.mocked(usageHomes).mockResolvedValue([]);
});

it("reads the usage in the reader's time and shows every Agent's together", async () => {
  const { container } = render(<UsageStatsDialog agents={agents} connected onClose={vi.fn()} />);
  await screen.findByText("11M");
  // Each Agent the user keeps, on its own.
  expect(vi.mocked(callAgentd).mock.calls).toEqual(["codex", "claude", "antigravity"].map((agent) => ["usage.stats", { utcOffsetMinutes: -new Date().getTimezoneOffset(), agents: [agent] }]));
  // A year of days, one square each, and today's is the darkest.
  expect(container.querySelectorAll(".usage-heatmap-grid .usage-cell")).toHaveLength(53 * 7);
  expect(container.querySelector(`[data-date="${today}"]`)?.className).toContain("level-4");
  const byAgent = screen.getByRole("heading", { name: "By Agent" }).parentElement!;
  expect(within(byAgent).getByText("Its account, every device")).toBeTruthy();
  expect(within(byAgent).getByText("Session records on this computer · 4 conversations")).toBeTruthy();
  expect(within(byAgent).getByText("Session records on this computer · 2 conversations")).toBeTruthy();
  expect(within(byAgent).queryByText("Grok Build")).toBeNull();
  expect(screen.getByRole("row", { name: /claude-haiku-4-5/ })).toBeTruthy();
  expect(screen.getByRole("row", { name: /gemini-3\.8-flash/ })).toBeTruthy();
});

it("says why an Agent has no numbers instead of showing zero", async () => {
  vi.mocked(callAgentd).mockResolvedValue({ agents: [{ ...reply.agents[0], unavailable: "not_reported", days: [], totals: { tokens: 0 } }, ...reply.agents.slice(1)] });
  render(<UsageStatsDialog agents={agents} connected onClose={vi.fn()} />);
  const byAgent = (await screen.findByRole("heading", { name: "By Agent" })).parentElement!;
  expect(screen.getByText("Total tokens").nextElementSibling?.textContent).toBe("2M");
  expect(within(byAgent).getByText("The account did not report usage: signed out, an API key, or the request failed.")).toBeTruthy();
  // Nothing to show on its own.
  expect(screen.queryByRole("tab", { name: "Codex" })).toBeNull();
});

// A-008: records that are not there, or not readable, are not zero usage.
it("says when an Agent has no records here, or when some could not be read", async () => {
  vi.mocked(callAgentd).mockResolvedValue({ agents: [
    reply.agents[0],
    { ...reply.agents[1], unreadable: 3 },
    { agent: "antigravity", source: "records", unavailable: "no_records", days: [], totals: { tokens: 0 }, models: [] },
  ] });
  render(<UsageStatsDialog agents={agents} connected onClose={vi.fn()} />);
  const byAgent = (await screen.findByRole("heading", { name: "By Agent" })).parentElement!;
  expect(within(byAgent).getByText("No session records on this computer: it has not been used here.")).toBeTruthy();
  expect(within(byAgent).getByText("3 records could not be read and are left out, so the numbers are too low.")).toBeTruthy();
  // Nothing to show on its own, and not in the total.
  expect(screen.queryByRole("tab", { name: "Antigravity" })).toBeNull();
  expect(screen.getByText("Total tokens").nextElementSibling?.textContent).toBe("10M");
  fireEvent.click(screen.getByRole("tab", { name: "Claude Code" }));
  expect(screen.getByRole("note").textContent).toBe("3 records could not be read and are left out, so the numbers are too low.");
});

it("shows one Agent's numbers, its models and where they come from", async () => {
  render(<UsageStatsDialog agents={agents} connected onClose={vi.fn()} />);
  fireEvent.click(await screen.findByRole("tab", { name: "Claude Code" }));
  expect(screen.getByText("Total tokens").nextElementSibling?.textContent).toBe("1M");
  expect(screen.getByText("Session records on this computer · 4 conversations · Input 900K (cached 800K) · output 100K")).toBeTruthy();
  expect(screen.queryByRole("heading", { name: "By Agent" })).toBeNull();
  fireEvent.click(screen.getByRole("tab", { name: "Codex" }));
  expect(screen.getByText("This source does not split usage by model.")).toBeTruthy();
  fireEvent.click(screen.getByRole("tab", { name: "Antigravity" }));
  expect(screen.getByText("Session records on this computer · 2 conversations · Input 990K (cached 900K) · output 10K (thinking 4K)")).toBeTruthy();
});

it("reads the Windows user's records too, and says where Codex's models come from", async () => {
  vi.mocked(usageHomes).mockResolvedValue(["/mnt/c/Users/Ada"]);
  vi.mocked(callAgentd).mockResolvedValue({ agents: [
    { ...reply.agents[0], modelsFrom: "records", models: [{ model: "gpt-6-astra", counts: { tokens: 110, input: 100, cached: 50, output: 10, reasoning: 5 } }] },
    reply.agents[1],
  ] });
  render(<UsageStatsDialog agents={agents} connected onClose={vi.fn()} />);
  await screen.findByRole("row", { name: /gpt-6-astra/ });
  expect(callAgentd).toHaveBeenCalledWith("usage.stats", { utcOffsetMinutes: -new Date().getTimezoneOffset(), otherHomes: ["/mnt/c/Users/Ada"], agents: ["codex"] });
  const note = "Codex's models come from this computer's records, so only what ran here; its total is its account's.";
  expect(screen.getByText(note)).toBeTruthy();
  // The account's total stands.
  fireEvent.click(screen.getByRole("tab", { name: "Codex" }));
  expect(screen.getByText("Total tokens").nextElementSibling?.textContent).toBe("9M");
  expect(screen.getByText(note)).toBeTruthy();
  fireEvent.click(screen.getByRole("tab", { name: "Claude Code" }));
  expect(screen.queryByText(note)).toBeNull();
});

it("names a hovered day and its tokens", async () => {
  const { container } = render(<UsageStatsDialog agents={agents} connected onClose={vi.fn()} />);
  await screen.findByText("11M");
  fireEvent.mouseEnter(container.querySelector(`[data-date="${today}"]`)!);
  expect(screen.getByRole("tooltip").textContent).toContain("4,000,000 tokens");
});

// A-013: each day's count is reachable without a pointer.
it("walks the days by keyboard, each named with its tokens", async () => {
  render(<UsageStatsDialog agents={agents} connected onClose={vi.fn()} />);
  await screen.findByText("11M");
  const grid = screen.getByRole("listbox", { name: /Tokens per day over the last 12 months/ });
  fireEvent.focus(grid);
  expect(grid.getAttribute("aria-activedescendant")).toBe(`usage-day-${today}`);
  expect(screen.getByRole("option", { selected: true }).getAttribute("aria-label")).toContain("4,000,000 tokens");
  expect(screen.getByRole("tooltip").textContent).toContain("4,000,000 tokens");
  fireEvent.keyDown(grid, { key: "ArrowLeft" });
  expect(grid.getAttribute("aria-activedescendant")).toBe(`usage-day-${addDays(today, -7)}`);
  expect(screen.getByRole("option", { selected: true }).getAttribute("aria-label")).toContain("no usage");
  fireEvent.keyDown(grid, { key: "End" });
  expect(grid.getAttribute("aria-activedescendant")).toBe(`usage-day-${today}`);
});

it("waits for the connection, and says when reading fails", async () => {
  const { rerender } = render(<UsageStatsDialog agents={agents} connected={false} onClose={vi.fn()} />);
  expect(screen.getByText("Connect to read usage.")).toBeTruthy();
  expect(callAgentd).not.toHaveBeenCalled();
  vi.mocked(callAgentd).mockRejectedValueOnce(new Error("agentd went away"));
  rerender(<UsageStatsDialog agents={agents} connected onClose={vi.fn()} />);
  await waitFor(() => expect(screen.getByRole("alert").textContent).toContain("agentd went away"));
  fireEvent.click(screen.getByRole("button", { name: "Refresh" }));
  await screen.findByText("11M");
});

// The year first, a month or a week on request, and
// in a week both its days and its hours.
it("shows a month as a calendar and a week as days and hours, the models following the period", async () => {
  const lastWeek = addDays(today, -8);
  vi.mocked(callAgentd).mockResolvedValue({ agents: [
    { agent: "claude", source: "records", sessions: 2, days: [{ date: today, tokens: 1_000_000 }, { date: lastWeek, tokens: 3_000_000 }],
      totals: { tokens: 4_000_000, input: 3_600_000, cached: 3_000_000, output: 400_000 },
      models: [{ model: "claude-haiku-4-5", counts: { tokens: 1_000_000 } }, { model: "claude-opus-5-5", counts: { tokens: 3_000_000 } }],
      hours: [{ date: today, hour: 9, tokens: 600_000 }, { date: today, hour: 15, tokens: 400_000 }, { date: lastWeek, hour: 10, tokens: 3_000_000 }],
      dayModels: [
        { date: today, model: "claude-haiku-4-5", counts: { tokens: 1_000_000, input: 900_000, cached: 800_000, output: 100_000 } },
        { date: lastWeek, model: "claude-opus-5-5", counts: { tokens: 3_000_000, input: 2_700_000, cached: 2_200_000, output: 300_000 } },
      ] },
  ] });
  const { container } = render(<UsageStatsDialog agents={agents} connected onClose={vi.fn()} />);
  expect((await screen.findByText("Total tokens")).nextElementSibling?.textContent).toBe("4M");
  expect(screen.getByRole("button", { name: "Year" }).getAttribute("aria-pressed")).toBe("true");

  fireEvent.click(screen.getByRole("button", { name: "Week" }));
  // Seven days ending today: today's day and hours, not last week's.
  expect(screen.getByText("Total").nextElementSibling?.textContent).toBe("1M");
  expect(container.querySelectorAll(".usage-week-day")).toHaveLength(7);
  expect(container.querySelectorAll(".usage-hours .usage-cell")).toHaveLength(7 * 24);
  expect(screen.getByText("Busiest hour").nextElementSibling?.textContent).toBe("9:00–10:00");
  expect(screen.getByRole("row", { name: /claude-haiku-4-5/ })).toBeTruthy();
  expect(screen.queryByRole("row", { name: /claude-opus-5-5/ })).toBeNull();
  expect((screen.getByRole("button", { name: "Later" }) as HTMLButtonElement).disabled).toBe(true);

  // A week earlier: last week's day and its model.
  fireEvent.click(screen.getByRole("button", { name: "Earlier" }));
  expect(screen.getByText("Total").nextElementSibling?.textContent).toBe("3M");
  expect(screen.getByRole("row", { name: /claude-opus-5-5/ })).toBeTruthy();
  expect((screen.getByRole("button", { name: "Later" }) as HTMLButtonElement).disabled).toBe(false);

  fireEvent.click(screen.getByRole("button", { name: "Month" }));
  // This month's calendar: every day of it, today's with its tokens.
  const days = container.querySelectorAll(".usage-month-day:not(.is-outside)");
  expect(days.length).toBeGreaterThanOrEqual(28);
  expect(screen.getAllByRole("img", { name: /: 1,000,000 tokens/ }).length).toBeGreaterThanOrEqual(1);
  fireEvent.click(screen.getByRole("button", { name: "Year" }));
  expect(container.querySelectorAll(".usage-heatmap-grid .usage-cell")).toHaveLength(53 * 7);
});

// Each Agent shown as it comes, the one with years of
// records last, and named while it is read.
it("shows each Agent as its numbers come, and names the ones still being read", async () => {
  let answer: (reply: ReadUsageStatsResponse) => void = () => undefined;
  vi.mocked(callAgentd).mockImplementation(async (_method, params) => {
    const [agent] = (params as { agents: string[] }).agents;
    if (agent === "claude") return await new Promise<ReadUsageStatsResponse>((resolve) => { answer = resolve; });
    return { agents: reply.agents.filter((item) => item.agent === agent) };
  });
  render(<UsageStatsDialog agents={agents} connected onClose={vi.fn()} />);
  expect((await screen.findByText("Total tokens")).nextElementSibling?.textContent).toBe("10M");
  expect(screen.getByRole("status").textContent).toBe("Still reading Claude Code; added when done.");
  expect((screen.getByRole("tab", { name: "Claude Code" }) as HTMLButtonElement).disabled).toBe(true);
  const byAgent = screen.getByRole("heading", { name: "By Agent" }).parentElement!;
  // In its place among the others.
  expect([...byAgent.querySelectorAll(".usage-agent-copy")].map((row) => row.textContent)).toEqual([
    "CodexIts account, every device", "Claude CodeReading usage…", "AntigravitySession records on this computer · 2 conversations",
  ]);
  expect((screen.getByRole("button", { name: "Refreshing…" }) as HTMLButtonElement).disabled).toBe(true);
  answer({ agents: [reply.agents[1]] });
  await waitFor(() => expect(screen.getByText("Total tokens").nextElementSibling?.textContent).toBe("11M"));
  expect(screen.queryByRole("status")).toBeNull();
  expect((screen.getByRole("tab", { name: "Claude Code" }) as HTMLButtonElement).disabled).toBe(false);
  expect((screen.getByRole("button", { name: "Refresh" }) as HTMLButtonElement).disabled).toBe(false);
});

// The total stays everything, and beside it how much of
// it the cache supplied; the writes to the cache said where they are counted.
it("says how much of the input the cache supplied, and what was written to it", async () => {
  vi.mocked(callAgentd).mockResolvedValue({ agents: [
    { ...reply.agents[0], modelsFrom: "records", models: [{ model: "gpt-6-astra", counts: { tokens: 1_000, input: 900, cached: 454, output: 100 } }] },
    { ...reply.agents[1], totals: { ...reply.agents[1].totals, cacheWrites: 50_000 },
      models: [{ model: "claude-haiku-4-5", counts: { ...reply.agents[1].models[0].counts, cacheWrites: 50_000 } }] },
    reply.agents[3],
  ] });
  render(<UsageStatsDialog agents={agents} connected onClose={vi.fn()} />);
  const total = (await screen.findByText("Total tokens")).parentElement!;
  // Codex's account does not split its total: the share is the others', and said so.
  expect(total.querySelector("small")?.textContent).toBe("About 85.0% from the cache");
  expect(screen.getByText("The share from the cache leaves out Codex: its account gives only totals.")).toBeTruthy();
  expect(screen.getByRole("columnheader", { name: "Cache writes" })).toBeTruthy();
  fireEvent.click(screen.getByRole("tab", { name: "Claude Code" }));
  expect(screen.getByText("Total tokens").parentElement!.querySelector("small")?.textContent).toBe("80.0% from the cache");
  expect(screen.getByText("Session records on this computer · 4 conversations · Input 900K (cached 800K, written to the cache 50K) · output 100K")).toBeTruthy();
  expect(screen.getByRole("row", { name: /claude-haiku-4-5/ }).textContent).toContain("50K");
  fireEvent.click(screen.getByRole("tab", { name: "Antigravity" }));
  expect(screen.queryByRole("columnheader", { name: "Cache writes" })).toBeNull();
  // Codex: no share under its account's total; its records' beside where it comes from.
  fireEvent.click(screen.getByRole("tab", { name: "Codex" }));
  expect(screen.getByText("Total tokens").parentElement!.querySelector("small")).toBeNull();
  expect(screen.getByText("Its account, every device · 45.4% from the cache in its records here")).toBeTruthy();
  expect(screen.queryByText(/leaves out/)).toBeNull();
});

it("shows Codex's longest turn as its account says it", async () => {
  vi.mocked(callAgentd).mockResolvedValue({ agents: [{ ...reply.agents[0], longestTurnSeconds: 12_366 }, reply.agents[1]] });
  render(<UsageStatsDialog agents={agents} connected onClose={vi.fn()} />);
  await screen.findByText("10M");
  expect(screen.queryByText("Longest turn")).toBeNull();
  fireEvent.click(screen.getByRole("tab", { name: "Codex" }));
  expect(screen.getByText("Longest turn").nextElementSibling?.textContent).toBe("3 h 26 min");
  expect(screen.getByText("Longest streak").nextElementSibling?.textContent).toBe("1 day");
  // Over a month, the period's own numbers.
  fireEvent.click(screen.getByRole("button", { name: "Month" }));
  expect(screen.queryByText("Longest turn")).toBeNull();
});

// A month's or a week's conversations, not every one.
it("counts the conversations of the period shown", async () => {
  const lastMonth = addDays(`${today.slice(0, 7)}-01`, -3);
  vi.mocked(callAgentd).mockResolvedValue({ agents: [
    { ...reply.agents[1], sessions: 4, days: [{ date: today, tokens: 1_000_000 }, { date: lastMonth, tokens: 5 }],
      sessionDays: [{ date: lastMonth, sessions: [0, 1, 2] }, { date: today, sessions: [2, 3] }] },
  ] });
  render(<UsageStatsDialog agents={agents} connected onClose={vi.fn()} />);
  const byAgent = (await screen.findByRole("heading", { name: "By Agent" })).parentElement!;
  expect(within(byAgent).getByText("Session records on this computer · 4 conversations")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Month" }));
  expect(within(byAgent).getByText("Session records on this computer · 2 conversations")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Earlier" }));
  expect(within(byAgent).getByText("Session records on this computer · 3 conversations")).toBeTruthy();
});

// The ledger: a deleted conversation's tokens stay
// counted and say so, and two resets, of the Agent in view or of all.
it("says what the ledger keeps, and resets the Agent in view once the user confirms", async () => {
  const from = new Date(2026, 10, 19, 20, 0).getTime();
  const ledgered = { agents: reply.agents.map((item) => item.agent === "claude" ? { ...item, ledger: { deletedConversations: 3, countingFromUnixMs: from } } : item) };
  vi.mocked(callAgentd).mockImplementation(async (method: string) => method === "usageStats.reset" ? { agents: ["claude"], mode: "clear_deleted", resetAtUnixMs: from } : ledgered);
  render(<UsageStatsDialog agents={agents} canReset connected onClose={vi.fn()} />);
  await screen.findByText("11M");
  fireEvent.click(screen.getByRole("tab", { name: /Claude Code/ }));
  const line = screen.getByText(/Includes 3 deleted conversations/);
  expect(line.textContent).toContain("Counted from");
  fireEvent.click(screen.getByRole("button", { name: "Reset…" }));
  const panel = screen.getByRole("region", { name: "Reset Claude Code" });
  const confirm = vi.spyOn(globalThis, "confirm").mockReturnValue(false);
  fireEvent.click(within(panel).getByRole("button", { name: "Forget deleted conversations" }));
  expect(confirm).toHaveBeenCalledWith("Forget the numbers of Claude Code's deleted conversations?");
  expect(vi.mocked(callAgentd).mock.calls.some(([method]) => method === "usageStats.reset")).toBe(false);
  confirm.mockReturnValue(true);
  const before = vi.mocked(callAgentd).mock.calls.length;
  fireEvent.click(within(panel).getByRole("button", { name: "Forget deleted conversations" }));
  await waitFor(() => expect(vi.mocked(callAgentd)).toHaveBeenCalledWith("usageStats.reset", { mode: "clear_deleted", agent: "claude" }));
  // The numbers are read again after it.
  await waitFor(() => expect(vi.mocked(callAgentd).mock.calls.slice(before + 1).some(([method]) => method === "usage.stats")).toBe(true));
  expect(screen.queryByRole("region", { name: "Reset Claude Code" })).toBeNull();
});

it("resets every Agent counted from records from the all view, and offers no reset to a service without one", async () => {
  vi.mocked(callAgentd).mockImplementation(async (method: string) => method === "usageStats.reset" ? { agents: ["claude", "antigravity"], mode: "from_now", resetAtUnixMs: 1 } : reply);
  const { unmount } = render(<UsageStatsDialog agents={agents} connected onClose={vi.fn()} />);
  await screen.findByText("11M");
  expect(screen.queryByRole("button", { name: "Reset…" })).toBeNull();
  unmount();
  render(<UsageStatsDialog agents={agents} canReset connected onClose={vi.fn()} />);
  await screen.findByText("11M");
  fireEvent.click(screen.getByRole("button", { name: "Reset…" }));
  const panel = screen.getByRole("region", { name: "Reset every Agent" });
  expect(within(panel).getByText("Codex's numbers are its account's and are not reset.")).toBeTruthy();
  vi.spyOn(globalThis, "confirm").mockReturnValue(true);
  fireEvent.click(within(panel).getByRole("button", { name: "Count from now" }));
  await waitFor(() => expect(vi.mocked(callAgentd)).toHaveBeenCalledWith("usageStats.reset", { mode: "from_now" }));
});
