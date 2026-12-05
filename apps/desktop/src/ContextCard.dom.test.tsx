// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

import { ContextCard } from "./ContextCard";
import { CLAUDE, CODEX, GROK } from "./sessionContext.test.fixtures";

afterEach(cleanup);

const openBreakdown = () => fireEvent.click(screen.getByRole("button", { name: "Breakdown" }));

// Opening the ring drew everything at once. The parts
// and the conversation's usage wait behind one row, closed each time.
it("opens on the share in use and compaction, the parts behind one row", () => {
  render(<ContextCard agentName="Codex" busy={false} onCompact={vi.fn()} reading={CODEX} />);
  expect(screen.getByText("Estimated")).toBeTruthy();
  const toggle = screen.getByRole("button", { name: "Breakdown" });
  expect(toggle.getAttribute("aria-expanded")).toBe("false");
  expect(document.querySelector(".context-card-rows")).toBeNull();
  expect(screen.queryByText("This conversation's usage")).toBeNull();
  openBreakdown();
  expect(toggle.getAttribute("aria-expanded")).toBe("true");
  expect(document.querySelector(".context-card-rows")).toBeTruthy();
  expect(screen.getByText("This conversation's usage")).toBeTruthy();
});

it("draws Claude Code's own count: its parts, what loads when used, and how far it compacts itself", () => {
  const onCompact = vi.fn();
  render(<ContextCard agentName="Claude Code" busy={false} onCompact={onCompact} reading={CLAUDE} />);
  expect(screen.getByText("Used 2%")).toBeTruthy();
  expect(screen.getByText("22k / 1M")).toBeTruthy();
  expect(screen.queryByText("Estimated")).toBeNull();
  openBreakdown();
  const rows = within(document.querySelector<HTMLElement>(".context-card-rows")!).getAllByRole("listitem").map((item) => item.textContent);
  expect(rows[0]).toBe("System prompt2.8k0.3%");
  expect(rows).toContain("Free space945k94.5%");
  expect(rows.at(-1)).toBe("System tools (deferred)（loads when used）14k—");
  expect(screen.getByText("945k until it compacts itself")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Compact now" }));
  expect(onCompact).toHaveBeenCalledOnce();
  // Its MCP tools, folded.
  expect(screen.getByText("MCP tools").closest("summary")?.textContent).toBe("MCP tools2");
});

it("marks Synchord's estimate, and says what the conversation used as the Agent counts it", () => {
  render(<ContextCard agentName="Codex" busy={false} onCompact={vi.fn()} reading={CODEX} />);
  expect(screen.getByText("Estimated")).toBeTruthy();
  openBreakdown();
  expect(screen.getByText("Codex reports only the total; Synchord estimated the parts.")).toBeTruthy();
  const usage = screen.getByText("This conversation's usage").closest(".context-card-usage") as HTMLElement;
  expect(within(usage).getByText("Codex reports")).toBeTruthy();
  expect(within(usage).getByText("12k · cached 10k (87%)")).toBeTruthy();
  expect(within(usage).getByText("5")).toBeTruthy();
});

// Grok Build reports each prompt alone, priced in its own ticks (grok_usage.rs,
// 1.0.77): the cost is the last turn's, said on that row, never the conversation's.
it("says Grok Build's last turn with its cost, and keeps a conversation's cost its own", () => {
  const { rerender } = render(<ContextCard agentName="Grok Build" busy={false} onCompact={vi.fn()} reading={{ ...GROK,
    lastUsage: { input: 30245, prompt: null, cachedInput: null, cacheRead: 28000, cacheWrite: null, output: 221, reasoning: 120, total: 30466, durationMs: null },
    cost: { usd: 0.020573536, partial: false, estimated: true } }} />);
  openBreakdown();
  const usage = () => screen.getByText("This conversation's usage").closest(".context-card-usage") as HTMLElement;
  expect(within(usage()).getByText("Last turn")).toBeTruthy();
  expect(within(usage()).getByText("30k · about $0.02")).toBeTruthy();
  expect(within(usage()).queryByText("about $0.02")).toBeNull();
  // A turn's fraction of a cent is said, not rounded to nothing.
  rerender(<ContextCard agentName="Grok Build" busy={false} onCompact={vi.fn()} reading={{ ...GROK,
    lastUsage: { input: 900, prompt: null, cachedInput: null, cacheRead: null, cacheWrite: null, output: 12, reasoning: null, total: 912, durationMs: null },
    cost: { usd: 0.00041, partial: false, estimated: true } }} />);
  expect(within(usage()).getByText("912 · about $0.0004")).toBeTruthy();
  // Codex's comes with the conversation's total: the last turn is tokens alone.
  rerender(<ContextCard agentName="Codex" busy={false} onCompact={vi.fn()} reading={{ ...CODEX, cost: { usd: 1.234, partial: false, estimated: true } }} />);
  expect(within(usage()).getByText("Last turn").nextSibling?.textContent).toBe("12k");
  expect(within(usage()).getByText("about $1.23")).toBeTruthy();
});

// Antigravity's Auto (2.32.1): its server's safety checks are in no count; the card says so in the reader's words.
it("says Antigravity's Auto safety checks behind the breakdown, and no other note", () => {
  render(<ContextCard agentName="Antigravity" busy={false} onCompact={vi.fn()} reading={{ ...GROK, notes: [
    "Includes 2 Auto safety-model checks (PolicyGuardian): Antigravity runs that command safety judge on the server outside recorded modelUsage and context window totals, so its calls and tokens are not reported or mixed into model or subagent counts.",
    "Estimated from recorded text at four Unicode characters per token."] }} />);
  expect(screen.queryByText(/2 Auto safety checks/)).toBeNull();
  openBreakdown();
  expect(screen.getByText(/^2 Auto safety checks: Antigravity's server judged commands leaving the sandbox/)).toBeTruthy();
  expect(screen.queryByText(/four Unicode characters/)).toBeNull();
});

it("names the part Grok Build does not break down, and says compaction as it goes", () => {
  const { rerender } = render(<ContextCard agentName="Grok Build" busy={false} onCompact={vi.fn()} reading={{ ...GROK, compaction: { id: null, state: "running", trigger: "manual", beforeTokens: null, afterTokens: null, reason: null } }} />);
  openBreakdown();
  expect(screen.getAllByRole("listitem").at(-1)?.textContent).toBe("In use, not broken down15k6.0%");
  expect(screen.getByText("Compacting…")).toBeTruthy();
  rerender(<ContextCard agentName="Grok Build" busy={false} onCompact={vi.fn()} reading={{ ...GROK, compaction: { id: null, state: "completed", trigger: "manual", beforeTokens: 27803, afterTokens: 19241, reason: null } }} />);
  expect(screen.getByText("Last compacted: 28k → 19k")).toBeTruthy();
  // Muse's compaction its closed conversation stopped: words, not crash_inferred.
  rerender(<ContextCard agentName="Muse Code" busy={false} onCompact={vi.fn()} reading={{ ...GROK, compaction: { id: null, state: "cancelled", trigger: "manual", beforeTokens: 29945, afterTokens: null, reason: "crash_inferred" } }} />);
  expect(screen.getByText("Compaction stopped before it finished; the context is as it was.")).toBeTruthy();
  expect(screen.queryByText(/crash_inferred/)).toBeNull();
  rerender(<ContextCard agentName="Grok Build" busy={false} onCompact={vi.fn()} reading={{ ...GROK, compaction: { id: null, state: "failed", trigger: "manual", beforeTokens: null, afterTokens: null, reason: "the model refused" } }} />);
  expect(screen.getByText("Compaction did not finish: the model refused")).toBeTruthy();
  rerender(<ContextCard agentName="Grok Build" busy onCompact={vi.fn()} reading={{ ...GROK, compactRefusal: "a scheduled run owns this conversation" }} />);
  expect((screen.getByRole("button", { name: "Compact now" }) as HTMLButtonElement).disabled).toBe(true);
});
