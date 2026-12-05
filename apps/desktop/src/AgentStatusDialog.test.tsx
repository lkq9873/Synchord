// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { AgentStatusDialog } from "./AgentStatusDialog";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { AgentHealth } from "./generated/AgentHealth";
import { reportedMoment } from "./QuotaMeters";
import { listenAgentdNotifications, callAgentd } from "./rpc";

vi.mock("./rpc", () => ({ callAgentd: vi.fn(), listenAgentdNotifications: vi.fn() }));
beforeEach(() => {
  vi.resetAllMocks();
  vi.mocked(listenAgentdNotifications).mockResolvedValue(() => undefined);
  vi.mocked(callAgentd).mockImplementation(async (method) => {
    if (method === "session.quota") return { quota: { revision: 1, status: "ready", windows: [{ label: "Live window", remainingPercent: 27 }], readAtMs: 1 } };
    throw Error(`Unexpected RPC ${method}`);
  });
});
afterEach(cleanup);

const agents: AgentDescriptor[] = [
  { id: "codex", name: "Codex", available: true, version: "0.155.1", capabilities: [], models: [], reasoningEfforts: [] },
  { id: "claude", name: "Claude Code", available: true, version: "2.1.280", capabilities: [], models: [], reasoningEfforts: [] },
];
const health: AgentHealth[] = [
  { id: "codex", available: true, auth: "signed_in", subscription: "Pro", quotas: [{ label: "Five hour", remainingPercent: 42 }], detail: "Signed in.", actions: [] },
  { id: "claude", available: true, auth: "signed_out", quotas: [], detail: "Signed out.", actions: [{ id: "sign_in", label: "Sign in", description: "Official login", destructive: false }] },
];
function page(overrides: Partial<Parameters<typeof AgentStatusDialog>[0]> = {}) {
  const props = { page: "usage" as const, agents, health, checking: false, connected: true, onCheck: vi.fn(), onAction: vi.fn(), onClose: vi.fn(), ...overrides };
  render(<AgentStatusDialog {...props} />);
  return props;
}
function card(name: string) {
  return within(screen.getByText(name).closest("article") as HTMLElement);
}

it("reads accounts and allowance once when it opens, and again only on Refresh", () => {
  const props = page();
  expect(props.onCheck).toHaveBeenCalledOnce();
  fireEvent.click(screen.getByRole("button", { name: "Refresh" }));
  expect(props.onCheck).toHaveBeenCalledTimes(2);
});

it("does not read while disconnected", () => {
  const props = page({ connected: false });
  expect(props.onCheck).not.toHaveBeenCalled();
  expect((screen.getByRole("button", { name: "Refresh" }) as HTMLButtonElement).disabled).toBe(true);
});

it("puts one Agent's account and allowance in one card, and its version on the other page", () => {
  page();
  const codex = card("Codex");
  expect(codex.getByText(/Pro/)).toBeTruthy();
  expect(codex.getByText("5 hours")).toBeTruthy();
  expect(codex.getByRole("meter", { name: "5 hours 58% used" })).toBeTruthy();
  expect(codex.queryByText("0.155.1")).toBeNull();
  expect(card("Claude Code").getByText("Sign in required")).toBeTruthy();
});

it("lists each Agent's version on the updates page, which reads nothing to open", () => {
  const props = page({ page: "updates" });
  expect(props.onCheck).not.toHaveBeenCalled();
  expect(screen.queryByRole("button", { name: "Refresh" })).toBeNull();
  expect(screen.getByRole("dialog", { name: "Agent updates" })).toBeTruthy();
  const rows = screen.getAllByRole("listitem");
  expect(within(rows[0]).getByText("0.155.1")).toBeTruthy();
  expect(within(rows[1]).getByText("2.1.280")).toBeTruthy();
  expect(screen.queryByText("5 hours")).toBeNull();
});

it("says which Agents are still being read, one card at a time", () => {
  page({ checking: true, checkingAgents: new Set(["claude"]), health: [health[0]] });
  // Signed in needs nothing of the person: no state beside the name.
  expect(card("Codex").queryByText("Signed in")).toBeNull();
  expect(card("Claude Code").getByText("Checking…")).toBeTruthy();
});

it("hands account actions to the page's owner", () => {
  const props = page();
  fireEvent.click(card("Claude Code").getByRole("button", { name: "More for Claude Code" }));
  fireEvent.click(card("Claude Code").getByRole("menuitem", { name: "Sign in / switch account" }));
  expect(props.onAction).toHaveBeenCalledWith("claude", health[1].actions[0]);
});

it("shows a card for an Agent that has no reading yet, instead of none", () => {
  page({ health: [], checking: true });
  expect(card("Codex").getByText("Checking…")).toBeTruthy();
});

it("shows the open conversation's live allowance in its own Agent's card", async () => {
  page({ liveSession: { agent: "claude", id: "live-claude", connected: true } });
  expect(await card("Claude Code").findByText("73% used")).toBeTruthy();
  expect(card("Codex").queryByText("73% used")).toBeNull();
});

it("draws an allowance once: the conversation's reading only where the account gave none", async () => {
  // The account's own windows for Claude Code are the same windows the open
  // conversation reads; drawn together they read as the allowance twice.
  page({ liveSession: { agent: "claude", id: "live-claude", connected: true },
    health: [health[0], { ...health[1], auth: "signed_in", quotas: [{ label: "Five hour", remainingPercent: 70, usedPercent: 30 }] }] });
  expect(card("Claude Code").getByRole("meter", { name: "5 hours 30% used" })).toBeTruthy();
  await act(async () => { await new Promise((resolve) => setTimeout(resolve, 20)); });
  expect(card("Claude Code").queryByText("73% used")).toBeNull();
});

/** Muse Code reports its plan only with a model call; its card has the last
 *  reading any Muse conversation received, from the account check, and says
 *  when Muse reported it. */
it("shows Muse Code's last reading in its card, with when Muse reported it", () => {
  const muse: AgentDescriptor = { id: "muse", name: "Muse Code", available: true, version: "1.3.0", capabilities: [], models: [], reasoningEfforts: [] };
  const observedAt = Date.now() - 7_200_000;
  page({ agents: [...agents, muse], health: [...health, { id: "muse", available: true, auth: "signed_in", authMethod: "Meta account",
    quotas: [{ label: "Weekly", usedPercent: 12, remainingPercent: 88, resetsAt: `Unix ${Math.floor((Date.now() + 86_400_000) / 1000)}` }],
    quotasObservedAtMs: observedAt, detail: "Muse Code reports a Meta account sign-in.", actions: [] }] });
  expect(card("Muse Code").getByRole("meter", { name: "7 days 12% used" })).toBeTruthy();
  expect(card("Muse Code").getByText(`as of ${reportedMoment(observedAt, Date.now(), "en")}`)).toBeTruthy();
  expect(card("Muse Code").getByText("Meta account")).toBeTruthy();
});

it("closes on Close", () => {
  const props = page();
  fireEvent.click(screen.getByRole("button", { name: "Close" }));
  expect(props.onClose).toHaveBeenCalledOnce();
});
