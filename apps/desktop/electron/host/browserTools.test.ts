import { describe, expect, it, vi } from "vitest";
import { BrowserTools, type AgentSites } from "./browserTools";
import type { BrowserPanes, BrowserPageState } from "./browserPanes";

const context = { requestId: "request-a", sessionId: "session-a", turnId: "turn-a" };
function setup(sites?: AgentSites) {
  const page: BrowserPageState = { browserId: "browser-a", sessionId: "session-a", generation: 5, url: "http://localhost/page", title: "Fixture", owner: "agent", loading: false, canGoBack: false };
  const panes = {
    list: () => [page], describeElement: () => ({ name: "Apply change", editable: true }),
    ready: vi.fn(async () => page), click: vi.fn(async () => ({ state: page })),
    type: vi.fn(async () => ({ state: page, value: "typed" })),
    inspect: vi.fn(async () => ({ state: page, elements: [], text: "Changed" })),
    screenshot: vi.fn(async () => ({ state: page, dataUrl: "data:image/png;base64,fixture", width: 80, height: 40 })),
    stop: vi.fn(() => { page.generation += 1; }), open: vi.fn(() => page),
  };
  const tools = new BrowserTools(panes as unknown as BrowserPanes, vi.fn(), sites);
  const connection = new AbortController();
  return { tools, panes, page, connection, signal: connection.signal };
}

describe("approved browser request ownership", () => {
  it("describes the exact target and replacement text without acting during preparation", async () => {
    const { tools, panes, signal } = setup();
    const prepared = await tools.request("browser.prepare", { context, operation: { action: "type", reference: "5:0", text: "first\nsecond" } }, signal);
    expect(JSON.stringify(prepared)).toContain("Apply change");
    expect(JSON.stringify(prepared)).toContain("first\\nsecond");
    expect(panes.type).not.toHaveBeenCalled();
    await tools.request("browser.execute", context, signal);
    expect(panes.type).toHaveBeenCalledWith("browser-a", "5:0", "first\nsecond");
    await expect(tools.request("browser.execute", context, signal)).rejects.toThrow("not pending");
  });

  it("refuses another session and another connection even with the same request ID", async () => {
    const { tools, panes, signal } = setup();
    await tools.request("browser.prepare", { context, operation: { action: "click", reference: "5:0" } }, signal);
    await expect(tools.request("browser.execute", { ...context, sessionId: "other" }, signal)).rejects.toThrow("owner");
    await expect(tools.request("browser.execute", context, new AbortController().signal)).rejects.toThrow("owner");
    expect(panes.click).not.toHaveBeenCalled();
  });

  it("drops a denied action without altering the user's page", async () => {
    const { tools, panes, signal } = setup();
    await tools.request("browser.prepare", { context, operation: { action: "click", reference: "5:0" } }, signal);
    tools.cancel(context, signal);
    await expect(tools.request("browser.execute", context, signal)).rejects.toThrow("not pending");
    expect(panes.click).not.toHaveBeenCalled();
    expect(panes.stop).not.toHaveBeenCalled();
  });

  it("refuses an approval after the page changed", async () => {
    const { tools, panes, page, signal } = setup();
    await tools.request("browser.prepare", { context, operation: { action: "click", reference: "5:0" } }, signal);
    page.generation += 1;
    await expect(tools.request("browser.execute", context, signal)).rejects.toThrow("page changed");
    expect(panes.click).not.toHaveBeenCalled();
  });

  for (const stop of ["cancel", "disconnect"] as const) {
    it(`does not perform a queued click after ${stop}`, async () => {
      const { tools, panes, signal, connection } = setup();
      let ready!: () => void;
      panes.ready.mockImplementation(() => new Promise((resolve) => { ready = () => resolve(panes.list()[0]); }));
      await tools.request("browser.prepare", { context, operation: { action: "click", reference: "5:0" } }, signal);
      const execution = tools.request("browser.execute", context, signal);
      const refused = expect(execution).rejects.toThrow("cancelled");
      if (stop === "cancel") tools.cancel(context, signal); else connection.abort();
      ready();
      await refused;
      expect(panes.click).not.toHaveBeenCalled();
      expect(panes.stop).toHaveBeenCalledWith("browser-a");
    });
  }

  it("offers reading for the conversation, and acting on the page's site only", async () => {
    const { tools, signal } = setup();
    expect(await tools.request("browser.prepare", { context, operation: { action: "inspect" } }, signal)).toMatchObject({ grant: { kind: "read", scope: "" } });
    tools.cancel(context, signal);
    expect(await tools.request("browser.prepare", { context, operation: { action: "click", reference: "5:0" } }, signal)).toMatchObject({ grant: { kind: "act", scope: "http://localhost" } });
    tools.cancel(context, signal);
    expect(await tools.request("browser.prepare", { context, operation: { action: "open", url: "https://example.com/a" } }, signal)).toMatchObject({ grant: { kind: "act", scope: "https://example.com" } });
  });

  // Sites the Agent may use without asking, in every conversation.
  it("asks nothing on a site the person always allows, reading or acting", async () => {
    const { tools, signal } = setup({ allows: (site) => site === "http://localhost", allow: vi.fn() });
    expect(await tools.request("browser.prepare", { context, operation: { action: "inspect" } }, signal)).toMatchObject({ allowed: true });
    tools.cancel(context, signal);
    expect(await tools.request("browser.prepare", { context, operation: { action: "click", reference: "5:0" } }, signal)).toMatchObject({ allowed: true });
    tools.cancel(context, signal);
    expect(await tools.request("browser.prepare", { context, operation: { action: "open", url: "https://example.com/a" } }, signal)).not.toHaveProperty("allowed");
  });

  it("keeps the site an action was prepared on when it is allowed always, and nothing else", async () => {
    const allow = vi.fn();
    const { tools, signal } = setup({ allows: () => false, allow });
    await tools.request("browser.prepare", { context, operation: { action: "open", url: "https://example.com/a" } }, signal);
    await expect(tools.request("browser.allow", { ...context, sessionId: "other" }, signal)).rejects.toThrow("owner");
    await tools.request("browser.allow", context, signal);
    expect(allow).toHaveBeenCalledWith("https://example.com");
    tools.cancel(context, signal);
    // Reading is allowed for a conversation, never kept for a site.
    await tools.request("browser.prepare", { context, operation: { action: "inspect" } }, signal);
    await expect(tools.request("browser.allow", context, signal)).rejects.toThrow("Only acting");
    expect(allow).toHaveBeenCalledTimes(1);
  });

  it("returns the image separately from the bounded textual result", async () => {
    const { tools, signal } = setup();
    await tools.request("browser.prepare", { context, operation: { action: "screenshot" } }, signal);
    const result = await tools.request("browser.execute", context, signal);
    expect(result).toMatchObject({ success: true, imageDataUrl: "data:image/png;base64,fixture" });
    expect((result as { text: string }).text).not.toContain("base64");
  });
});

/** A page the user lent from its tab stays on its site. */
describe("a page the user lent", () => {
  it("says it is the user's own page, and refuses before asking to take it elsewhere", async () => {
    const { tools, page, signal } = setup();
    page.url = "https://example.com/issues/1";
    page.shared = { page: "page-1", origin: "https://example.com", suspended: false };
    const prepared = await tools.request("browser.prepare", { context, operation: { action: "inspect" } }, signal);
    expect(JSON.stringify(prepared)).toContain("your own page tab, lent to this conversation");
    tools.cancel(context, signal);
    await expect(tools.request("browser.prepare", { context: { ...context, requestId: "request-b" }, operation: { action: "open", url: "https://attacker.example.net/" } }, signal))
      .rejects.toMatchObject({ reason: "blockedTarget" });
    page.shared = { ...page.shared, suspended: true };
    await expect(tools.request("browser.prepare", { context: { ...context, requestId: "request-c" }, operation: { action: "inspect" } }, signal))
      .rejects.toMatchObject({ reason: "blockedTarget" });
  });
});
