// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

import { ContextControl } from "./ContextPanel";
import { callAgentd } from "./rpc";
import { CLAUDE } from "./sessionContext.test.fixtures";

vi.mock("./rpc", () => ({ callAgentd: vi.fn(), listenAgentdNotifications: vi.fn(async () => () => undefined) }));
afterEach(() => { cleanup(); vi.clearAllMocks(); });

function control(props: Partial<Parameters<typeof ContextControl>[0]> = {}) {
  const handlers = { onCompact: vi.fn(), onShowDetails: vi.fn(), onOpenUsage: vi.fn() };
  render(<ContextControl agentName="Codex" allowance={{ kind: "account", quotas: [{ label: "5-hour limit", remainingPercent: 70 }], reading: false, onRead: vi.fn() }}
    busy={false} canCompact canShowDetails reading={{ used: 45_000, size: 200_000, fraction: 0.225 }} {...handlers} {...props} />);
  return handlers;
}

it("opens from the ring onto the window's fill, compaction and the plan's allowance", () => {
  const { onCompact, onShowDetails, onOpenUsage } = control();
  fireEvent.click(screen.getByRole("button", { name: /Context window: 23%/ }));
  const panel = screen.getByRole("group", { name: "Context window" });
  expect(within(panel).getByText("45k / 200k (23%)")).toBeTruthy();
  expect(within(panel).getByRole("meter", { name: "Context window" }).getAttribute("aria-valuenow")).toBe("23");
  expect(within(panel).getByText("155k left in the window")).toBeTruthy();
  // The allowance as the share used, as the plan counts it.
  expect(within(panel).getByText("5-hour limit")).toBeTruthy();
  expect(within(panel).getByText("30%")).toBeTruthy();
  fireEvent.click(within(panel).getByRole("button", { name: "Compact now" }));
  expect(onCompact).toHaveBeenCalledOnce();
  fireEvent.click(screen.getByRole("button", { name: /Context window: 23%/ }));
  fireEvent.click(screen.getByRole("button", { name: "Show the breakdown" }));
  expect(onShowDetails).toHaveBeenCalledOnce();
  fireEvent.click(screen.getByRole("button", { name: /Context window: 23%/ }));
  fireEvent.click(screen.getByRole("button", { name: /Plan usage · Codex/ }));
  expect(onOpenUsage).toHaveBeenCalledOnce();
});

it("still offers the allowance for an Agent that reports no window, and reads it on request", () => {
  const onRead = vi.fn();
  control({ agentName: "Antigravity", reading: undefined, canCompact: false, canShowDetails: false, allowance: { kind: "account", reading: false, onRead } });
  fireEvent.click(screen.getByRole("button", { name: "Plan usage" }));
  const panel = screen.getByRole("group", { name: "Context window" });
  expect(within(panel).getByText("Antigravity does not report its context window")).toBeTruthy();
  expect(within(panel).getByText("Not read yet")).toBeTruthy();
  expect(within(panel).queryByRole("button", { name: "Compact now" })).toBeNull();
  fireEvent.click(within(panel).getByRole("button", { name: "Read allowance" }));
  expect(onRead).toHaveBeenCalledOnce();
});

it("holds compaction and the breakdown while a turn runs", () => {
  control({ busy: true });
  fireEvent.click(screen.getByRole("button", { name: /Context window: 23%/ }));
  expect((screen.getByRole("button", { name: "Compact now" }) as HTMLButtonElement).disabled).toBe(true);
  expect((screen.getByRole("button", { name: "Show the breakdown" }) as HTMLButtonElement).disabled).toBe(true);
});

/** A Muse Code conversation that is not running has the last reading any
 *  Muse conversation received: said with its time, and a window that has
 *  reset since as reset rather than at its old share. */
it("says when a kept reading was reported, and which window has reset since", () => {
  const observedAtMs = Date.now() - 7_200_000;
  const future = Math.floor((Date.now() + 86_400_000) / 1000);
  control({ agentName: "Muse Code", allowance: { kind: "account", observedAtMs, reading: false, onRead: vi.fn(), quotas: [
    { label: "Five hour", resetsAt: `Unix ${Math.floor((Date.now() - 3_600_000) / 1000)}` },
    { label: "Weekly", usedPercent: 12, remainingPercent: 88, resetsAt: `Unix ${future}` },
  ] } });
  fireEvent.click(screen.getByRole("button", { name: /Context window: 23%/ }));
  const panel = screen.getByRole("group", { name: "Context window" });
  const time = new Intl.DateTimeFormat("en", { dateStyle: "short", timeStyle: "short" }).format(observedAtMs);
  expect(within(panel).getByText(`Reported ${time}`)).toBeTruthy();
  expect(within(panel).getByText("Reset since")).toBeTruthy();
  expect(within(panel).getByText("12%")).toBeTruthy();
});

/** A running Muse Code conversation that has made no model call yet shows the
 *  reading its host started from, and says when Muse reported it. */
it("says when a running conversation's reading was reported", async () => {
  const readAtMs = Date.now() - 7_200_000;
  vi.mocked(callAgentd).mockResolvedValue({ quota: { revision: 1, status: "ready", readAtMs,
    windows: [{ label: "Weekly", usedPercent: 12, remainingPercent: 88, resetsAt: `Unix ${Math.floor((Date.now() + 86_400_000) / 1000)}` }] } });
  control({ agentName: "Muse Code", allowance: { kind: "live", sessionId: "live-muse", connected: true } });
  fireEvent.click(screen.getByRole("button", { name: /Context window: 23%/ }));
  const panel = screen.getByRole("group", { name: "Context window" });
  const time = new Intl.DateTimeFormat("en", { dateStyle: "short", timeStyle: "short" }).format(readAtMs);
  expect(await within(panel).findByText(`Reported ${time}`)).toBeTruthy();
  expect(within(panel).getByText("12%")).toBeTruthy();
});

// Antigravity's account has several pools; the card shows only the one the
// conversation's model draws on (all of them took
// too much room, and Gemini 4's was cut off below four rows). Usage shows all.
it("shows only the pool the conversation's model draws on in the account's allowance", () => {
  const pools = [
    { label: "Seven day · Gemini Models", remainingPercent: 97 },
    { label: "Five hour · Gemini Models", remainingPercent: 100 },
    { label: "Seven day · Claude and GPT models", remainingPercent: 100 },
    { label: "Five hour · Claude and GPT models", remainingPercent: 95 },
    { label: "Seven day · Gemini 4 Models", remainingPercent: 13, resetsAt: "2099-01-01T00:00:00Z" },
    { label: "Five hour · Gemini 4 Models", remainingPercent: 60 },
  ];
  const rows = (model: string, quotas = pools) => {
    const view = render(<ContextControl agentName="Antigravity" allowance={{ kind: "account", quotas, reading: false, model }}
      busy={false} canCompact={false} canShowDetails={false} onCompact={vi.fn()} onOpenUsage={vi.fn()} onShowDetails={vi.fn()} />);
    fireEvent.click(screen.getByRole("button", { name: "Plan usage" }));
    const shown = [...document.querySelectorAll(".usage-bars li .usage-label")].map((label) => label.textContent);
    view.unmount();
    return shown;
  };
  // The most specific pool naming it wins: Gemini 4 Models, not Gemini Models.
  expect(rows("Gemini 4 Argon (High)")).toEqual(["7 days · Gemini 4 Models", "5 hours · Gemini 4 Models"]);
  expect(rows("Gemini 3.8 Flash (Low)")).toEqual(["7 days · Gemini Models", "5 hours · Gemini Models"]);
  expect(rows("Claude Sonnet 5 (Thinking)")).toEqual(["7 days · Claude and GPT models", "5 hours · Claude and GPT models"]);
  expect(rows("GPT-OSS 120B (Medium)")).toEqual(["7 days · Claude and GPT models", "5 hours · Claude and GPT models"]);
  // A model's own reading, where no pool names it, is its pool.
  expect(rows("Gemini 4 Argon (High)", [...pools.slice(0, 4), { label: "Gemini 4 Argon", remainingPercent: 13 }])).toEqual(["Gemini 4 Argon"]);
  // None naming it: all, as before, four rows at most.
  expect(rows("Some New Model", pools)).toHaveLength(4);
  // Where the service names each window's models, the conversation's own ID decides, with no guessing by name.
  const told = pools.map((pool) => ({ ...pool, models: pool.label.endsWith("Gemini 4 Models") ? ["Gemini 4 Argon (High)", "Gemini 4 Argon (Low)"]
    : pool.label.endsWith("Gemini Models") ? ["Gemini 3.8 Flash (Low)", "Gemini 3.8 Flash (High)"] : ["Claude Sonnet 5 (Thinking)"] }));
  expect(rows("Gemini 4 Argon (Low)", told)).toEqual(["7 days · Gemini 4 Models", "5 hours · Gemini 4 Models"]);
  expect(rows("Claude Sonnet 5 (Thinking)", told)).toEqual(["7 days · Claude and GPT models", "5 hours · Claude and GPT models"]);
  // GPT-OSS is in no window's list: the name "Claude and GPT models" is not taken for it.
  expect(rows("GPT-OSS 120B (Medium)", told)).toHaveLength(4);
});

// Antigravity's meter is asked of its server, never pushed: opening the ring asks.
it("reads a live Antigravity conversation's meter afresh when it is opened", async () => {
  vi.mocked(callAgentd).mockResolvedValue({ quota: { status: "ready", revision: 2, readAtMs: Date.now(), windows: [{ label: "Gemini 4 Argon (High)", remainingPercent: 13 }] } });
  render(<ContextControl agentName="Antigravity" allowance={{ kind: "live", sessionId: "ag", connected: true, readOnOpen: true }}
    busy={false} canCompact={false} canShowDetails={false} onCompact={vi.fn()} onOpenUsage={vi.fn()} onShowDetails={vi.fn()} />);
  expect(callAgentd).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Plan usage" }));
  await screen.findByText("Gemini 4 Argon (High)");
  expect(callAgentd).toHaveBeenCalledWith("session.quota", { sessionId: "ag", refresh: true });
  expect(screen.getByText("87%")).toBeTruthy();
});

it("reads the service's context when opened, and draws the card from it", () => {
  const read = vi.fn();
  control({ agentName: "Claude Code", context: { reading: CLAUDE, read } });
  fireEvent.click(screen.getByRole("button", { name: /Context window: 2%/ }));
  expect(read).toHaveBeenCalledOnce();
  const panel = screen.getByRole("group", { name: "Context window" });
  expect(within(panel).getByText("Used 2%")).toBeTruthy();
  // The card is the breakdown: no second way to ask for it.
  expect(within(panel).queryByRole("button", { name: "Show the breakdown" })).toBeNull();
});
