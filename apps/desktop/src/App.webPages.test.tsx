// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import type { WebPageState } from "./desktopHostContract";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { CreateSessionResponse } from "./generated/CreateSessionResponse";
import type { DurableSession } from "./generated/DurableSession";
import type { GetDurableStateResponse } from "./generated/GetDurableStateResponse";
import type { SessionEvent } from "./generated/SessionEvent";
import { resetWebBrowserSettings } from "./webBrowserSettings";

const api = vi.hoisted(() => ({ call: vi.fn(), connect: vi.fn() }));
vi.mock("./rpc", async (original) => ({
  ...await original<typeof import("./rpc")>(),
  callAgentd: api.call,
  connectAgentd: api.connect,
  disconnectAgentd: vi.fn().mockResolvedValue(undefined),
  listenAgentd: vi.fn().mockResolvedValue(() => undefined),
  listenCompanionOpenSession: vi.fn().mockResolvedValue(() => undefined),
  listenCompanionRequests: vi.fn().mockResolvedValue(() => undefined),
  probeWslHost: vi.fn().mockResolvedValue({ hostKind: "native", presence: "available", distros: [], agentd: { status: "found" }, embedded: { available: false } }),
}));

// The host as far as the panel's web pages need it.
const host = vi.hoisted(() => ({
  invoke: vi.fn(),
  listeners: new Map<string, Set<(payload: unknown) => void>>(),
  emit(event: string, payload: unknown) { for (const handler of host.listeners.get(event) ?? []) handler(payload); },
  held: { apps: [] as unknown[], pages: [] as unknown[] },
  history: [] as { url: string; title: string; visitedAtMs: number }[],
  downloads: [] as ({ id: string; state: string } & Record<string, unknown>)[],
  browserPages: [] as Record<string, unknown>[],
  picked: null as Record<string, unknown> | null,
  browserSettings: { linksInPanel: true, cookiesUntilQuit: false, agentSites: [] as string[] },
}));
vi.mock("./desktopHost", async (original) => {
  const actual = await original<typeof import("./desktopHost")>();
  return {
    ...actual,
    // Every listener hears an event, as the host's bridge delivers it.
    listenHost: vi.fn(async (event: string, handler: (payload: unknown) => void) => {
      const handlers = host.listeners.get(event) ?? new Set();
      handlers.add(handler);
      host.listeners.set(event, handlers);
      return () => { handlers.delete(handler); };
    }),
    invokeHost: vi.fn(async (command: string, payload: Record<string, unknown>) => {
      host.invoke(command, payload);
      if (command === "webAppList") return host.held.apps;
      if (command === "webPageList") return host.held.pages;
      if (command === "webHistoryList") {
        const query = String(payload?.query ?? "").toLowerCase();
        return host.history.filter((entry) => !query || entry.url.includes(query) || entry.title.toLowerCase().includes(query));
      }
      if (command === "webHistoryClear") { host.history = []; return undefined; }
      if (command === "webDownloadList") return host.downloads;
      if (command === "webPageShare") {
        const lent = { browserId: "browser-9", sessionId: payload.sessionId, url: "https://example.com/", title: "Example Domain", loading: false, canGoBack: false, generation: 1, owner: "agent",
          shared: { page: payload.page, origin: "https://example.com", suspended: false } };
        host.browserPages = [lent];
        return lent;
      }
      if (command === "webPageUnshare") { host.browserPages = []; return undefined; }
      if (command === "webPagePick") return host.picked;
      if (command === "webBrowserSettings") return host.browserSettings;
      if (command === "setWebBrowserSettings") { host.browserSettings = { ...host.browserSettings, ...payload }; return host.browserSettings; }
      if (command === "webPageStopPick") return undefined;
      if (command === "browserList") return host.browserPages;
      if (command === "browserSetBounds") return host.browserPages[0];
      if (command === "webDownloadsClear") { host.downloads = host.downloads.filter((item) => item.state === "progressing"); return undefined; }
      if (command === "webDownloadCancel" || command === "webDownloadShow") return undefined;
      if (command === "webPageZoom") return { ...page(String(payload.page), "https://example.com/"), ...(payload.action === "reset" ? {} : { zoom: 110 }) };
      if (command === "webPageFind" || command === "webPageStopFind" || command === "webPagesClearData") return undefined;
      if (command === "webPageOpen") return page("page-1", String(payload.url));
      if (command === "webPageLoad") return page(String(payload.page), String(payload.url));
      if (command.startsWith("webPage") || command.startsWith("webApp")) return page(String(payload.page ?? "page-1"), "https://example.com/");
      return actual.invokeHost(command as never, payload as never);
    }),
  };
});

function page(id: string, url: string, title = ""): WebPageState {
  return { page: id, url, title, loading: false, canGoBack: false, canGoForward: false };
}

const codex: AgentDescriptor = { id: "codex", name: "Codex", available: true, capabilities: [], models: [], reasoningEfforts: [] };
const saved: DurableSession = { sessionId: "a", workspaceRoot: "alpha", workspacePath: "/projects/alpha", agent: "codex", agentVersion: "test", transport: "native", title: "Conversation a", favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 2 };
const opened: CreateSessionResponse = {
  agent: { id: "codex", name: "Codex", version: "test", protocolVersion: 1 }, openedExisting: true, nativeResumed: true, interruptedTurn: false, pendingApprovalsDropped: false,
  snapshot: { sessionId: "a", workspaceRoot: "alpha", workspacePath: "/projects/alpha", transport: "native", runtime: "ready", seq: 0, configOptions: [], commands: [], turns: [], acceptsImagePrompts: true },
};

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  host.listeners.clear();
  host.held = { apps: [], pages: [] };
  host.history = [];
  host.downloads = [];
  host.browserPages = [];
  host.browserSettings = { linksInPanel: true, cookiesUntilQuit: false, agentSites: ["https://github.com"] };
  resetWebBrowserSettings();
  const state: GetDurableStateResponse = {
    schemaVersion: 1,
    settings: { preferredAgent: "codex", hiddenBuiltinAgents: [], builtinAgentOrder: ["codex", "claude", "antigravity", "grok", "muse"] },
    projects: [{ workspaceRoot: "alpha", workspacePath: "/projects/alpha", lastOpenedAtUnixMs: 2 }],
    sessions: [saved],
  };
  api.connect.mockResolvedValue({ protocolVersion: 1 });
  api.call.mockImplementation(async (method: string) => {
    if (method === "agent.list") return { agents: [codex] };
    if (method === "state.snapshot") return state;
    if (method === "session.open") return opened;
    if (method === "session.events") return { events: [], hasMore: false, snapshotSeq: 0, compactedPrefixOmitted: false };
    if (method === "git.status") return { repository: false, revision: "fixture", changes: [] };
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "review.list" ) return { reviews: [] };
    if (method === "session.focus") return {};
    throw new Error(`Unexpected test RPC: ${method}`);
  });
});
afterEach(cleanup);

const tabs = () => screen.getAllByRole("tab").filter((tab) => tab.closest(".dock-tabs")).map((tab) => tab.textContent);

async function openConversation() {
  const { container } = render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(screen.getByRole("button", { name: /Conversation a.*Codex/ }));
  const composer = () => screen.getByRole<HTMLTextAreaElement>("textbox", { name: /Ask the agent, paste or drop files…/ });
  await waitFor(() => expect(composer().disabled).toBe(false));
  const shell = container.querySelector<HTMLElement>(".workbench-shell")!;
  return { press: (key: string) => fireEvent.keyDown(shell, { key, ctrlKey: true, shiftKey: true }) };
}

async function openAddress(press: (key: string) => void, typed: string) {
  press("B");
  const newTab = await screen.findByRole("region", { name: "New tab" });
  const field = within(newTab).getByRole("textbox", { name: "Address" });
  fireEvent.change(field, { target: { value: typed } });
  await act(async () => { fireEvent.submit(field.closest("form")!); });
}

/**
 * The panel's own web pages: what is typed in a new tab opens as a page
 * of its own, named by its title, with an address bar that goes where it says.
 */
it("opens what is typed in a new tab as a page, named by its title", async () => {
  const { press } = await openConversation();
  await openAddress(press, "example.com");
  expect(host.invoke).toHaveBeenCalledWith("webPageOpen", { url: "https://example.com/" });
  // The page takes the new tab's place.
  expect(tabs()).toEqual(["example.com"]);
  expect(screen.getByRole("tab", { name: "example.com", selected: true })).toBeTruthy();
  act(() => host.emit("web-page-state", page("page-1", "https://example.com/", "Example Domain")));
  expect(screen.getByRole("tab", { name: "Example Domain", selected: true })).toBeTruthy();

  const address = screen.getByRole<HTMLInputElement>("textbox", { name: "Address" });
  expect(address.value).toBe("https://example.com/");
  fireEvent.change(address, { target: { value: "electron docs" } });
  await act(async () => { fireEvent.submit(address.closest("form")!); });
  expect(host.invoke).toHaveBeenCalledWith("webPageLoad", { page: "page-1", url: "https://www.google.com/search?q=electron%20docs" });
});

it("adds a page a link opened beside its opener, and closes a page with its tab", async () => {
  const { press } = await openConversation();
  await openAddress(press, "https://example.com/");
  act(() => host.emit("web-page-opened", { page: page("page-2", "https://example.com/docs", "Docs"), opener: "page-1" }));
  expect(tabs()).toEqual(["example.com", "Docs"]);
  expect(screen.getByRole("tab", { name: "Docs", selected: true })).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Close Docs" }));
  expect(host.invoke).toHaveBeenCalledWith("webPageClose", { page: "page-2" });
  expect(tabs()).toEqual(["example.com"]);
});

it("brings back the pages and web apps the host still holds after a reload", async () => {
  host.held = { apps: [{ app: "claude", url: "https://claude.ai/", title: "Claude", loading: false, canGoBack: false, canGoForward: false }], pages: [page("page-7", "https://example.org/", "Example Org")] };
  await openConversation();
  fireEvent.click(within(document.querySelector<HTMLElement>(".workbench-header")!).getByRole("button", { name: "Show panel" }));
  await waitFor(() => expect(tabs()).toEqual(["New tab", "Claude", "Example Org"]));
});


/**
 * Where the pages went: the last few on a new tab, all of them in the
 * history tab, each opening again as a page; clearing asks first.
 */
it("shows recent pages on a new tab and the history in its own tab", async () => {
  host.history = [
    { url: "https://example.com/docs", title: "Docs", visitedAtMs: Date.UTC(2026, 8, 28, 1) },
    { url: "https://example.org/", title: "", visitedAtMs: Date.UTC(2026, 8, 27, 1) },
  ];
  const { press } = await openConversation();
  press("B");
  const newTab = await screen.findByRole("region", { name: "New tab" });
  expect(await within(newTab).findByRole("button", { name: /^Docs/ })).toBeTruthy();
  expect(within(newTab).getByRole("button", { name: /^example\.org/ })).toBeTruthy();

  fireEvent.click(within(newTab).getByRole("button", { name: /^History/ }));
  const history = await screen.findByRole("region", { name: "History" });
  expect(await within(history).findByRole("button", { name: /^Docs/ })).toBeTruthy();
  // One visit removed on its own.
  expect(within(history).getByRole("button", { name: "Remove this visit to Docs" })).toBeTruthy();
  fireEvent.change(within(history).getByRole("textbox", { name: "Search history" }), { target: { value: "org" } });
  await waitFor(() => expect(within(history).queryByRole("button", { name: /^Docs/ })).toBeNull());
  expect(host.invoke).toHaveBeenCalledWith("webHistoryList", { query: "org", limit: 200 });

  // A visit opens again as a page beside the history.
  await act(async () => { fireEvent.click(within(history).getByRole("button", { name: /^example\.org/ })); });
  expect(host.invoke).toHaveBeenCalledWith("webPageOpen", { url: "https://example.org/" });
  expect(tabs()).toEqual(["History", "example.org"]);

  fireEvent.click(screen.getByRole("tab", { name: "History" }));
  const again = await screen.findByRole("region", { name: "History" });
  await act(async () => { fireEvent.click(await within(again).findByRole("button", { name: "Remove this visit to example.org" })); });
  expect(host.invoke).toHaveBeenCalledWith("webHistoryRemove", { url: "https://example.org/", visitedAtMs: Date.UTC(2026, 8, 27, 1) });
  fireEvent.click(await within(again).findByRole("button", { name: "Clear history" }));
  expect(host.invoke).not.toHaveBeenCalledWith("webHistoryClear", undefined);
  expect(within(again).getByText("Clear every page from the history?")).toBeTruthy();
  await act(async () => { fireEvent.click(within(again).getAllByRole("button", { name: "Clear history" }).at(-1)!); });
  expect(host.invoke).toHaveBeenCalledWith("webHistoryClear", undefined);
  expect(await within(again).findByText(/No pages yet/)).toBeTruthy();
});

/**
 * A page's ⋯ menu, as a browser's: find in the page, zoom, the
 * history, and clearing what the pages keep, after asking.
 */
it("finds in a page, zooms it, and clears browsing data after asking", async () => {
  const { press } = await openConversation();
  await openAddress(press, "example.com");
  const pane = () => screen.getByRole("region", { name: "example.com" });
  const more = () => within(pane()).getByRole("button", { name: "More" });

  fireEvent.click(more());
  fireEvent.click(within(pane()).getByRole("menuitem", { name: /Find in page/ }));
  const find = await within(pane()).findByRole("textbox", { name: "Find in page" });
  fireEvent.change(find, { target: { value: "pool" } });
  expect(host.invoke).toHaveBeenLastCalledWith("webPageFind", { page: "page-1", text: "pool", forward: true, findNext: false });
  act(() => host.emit("web-page-found", { page: "page-1", matches: 5, active: 2 }));
  expect(within(pane()).getByText("2 of 5")).toBeTruthy();
  fireEvent.submit(find.closest("form")!);
  expect(host.invoke).toHaveBeenLastCalledWith("webPageFind", { page: "page-1", text: "pool", forward: true, findNext: true });
  fireEvent.keyDown(find, { key: "Escape" });
  expect(host.invoke).toHaveBeenLastCalledWith("webPageStopFind", { page: "page-1" });
  expect(within(pane()).queryByRole("textbox", { name: "Find in page" })).toBeNull();
  // Ctrl+F pressed in the page opens it again; Ctrl+L goes to the address.
  act(() => host.emit("web-page-key", { page: "page-1", key: "find" }));
  expect(await within(pane()).findByRole("textbox", { name: "Find in page" })).toBeTruthy();
  act(() => host.emit("web-page-key", { page: "page-1", key: "address" }));
  expect(document.activeElement).toBe(within(pane()).getByRole("textbox", { name: "Address" }));

  fireEvent.click(more());
  await act(async () => { fireEvent.click(within(pane()).getByRole("menuitem", { name: "Zoom in" })); });
  expect(host.invoke).toHaveBeenCalledWith("webPageZoom", { page: "page-1", action: "in" });
  expect(within(pane()).getByRole("button", { name: "110%" })).toBeTruthy();

  // Zooming leaves the menu open, to zoom again, as a browser's does.
  fireEvent.click(within(pane()).getByRole("menuitem", { name: /Clear browsing data/ }));
  const dialog = screen.getByRole("dialog", { name: "Clear browsing data?" });
  expect(within(dialog).getByText(/signs you out of every site/)).toBeTruthy();
  await act(async () => { fireEvent.click(within(dialog).getByRole("button", { name: "Clear browsing data" })); });
  expect(host.invoke).toHaveBeenCalledWith("webPagesClearData", undefined);
  expect(screen.queryByRole("dialog")).toBeNull();

  fireEvent.click(more());
  fireEvent.click(within(pane()).getByRole("menuitem", { name: /History/ }));
  expect(screen.getByRole("tab", { name: "History", selected: true })).toBeTruthy();
});

/**
 * What the pages download: its tab comes beside the page when a file
 * starts, without taking the page away, and follows it to the end.
 */
it("brings the downloads beside a page when one starts, and follows it", async () => {
  const { press } = await openConversation();
  await openAddress(press, "example.com");
  const file = { id: "download-1", filename: "report.pdf", url: "https://example.com/report.pdf", receivedBytes: 10, totalBytes: 100, startedAtMs: 1 };
  act(() => host.emit("web-download", { ...file, state: "progressing" }));
  expect(tabs()).toEqual(["example.com", "Downloads1"]);
  expect(screen.getByRole("tab", { name: "example.com", selected: true })).toBeTruthy();

  fireEvent.click(screen.getByRole("tab", { name: /^Downloads/ }));
  const list = screen.getByRole("region", { name: "Downloads" });
  expect(within(list).getByText("report.pdf")).toBeTruthy();
  expect(within(list).getByText(/10 B \/ 100 B/)).toBeTruthy();
  fireEvent.click(within(list).getByRole("button", { name: "Cancel" }));
  expect(host.invoke).toHaveBeenCalledWith("webDownloadCancel", { id: "download-1" });

  act(() => host.emit("web-download", { ...file, receivedBytes: 100, state: "completed" }));
  expect(within(list).getByText(/Done/)).toBeTruthy();
  fireEvent.click(within(list).getByRole("button", { name: "Show in folder" }));
  expect(host.invoke).toHaveBeenCalledWith("webDownloadShow", { id: "download-1" });
  expect(tabs()).toEqual(["example.com", "Downloads"]);

  host.downloads = [{ ...file, receivedBytes: 100, state: "completed" }];
  await act(async () => { fireEvent.click(within(list).getByRole("button", { name: "Clear list" })); });
  expect(host.invoke).toHaveBeenCalledWith("webDownloadsClear", undefined);
  expect(await within(screen.getByRole("region", { name: "Downloads" })).findByText(/Nothing downloaded yet/)).toBeTruthy();
});


/**
 * A page of the user's own, lent to the conversation in view:
 * said on the page who has it and on which site, paused when it leaves it,
 * taken back at any time; the Browser tab points to the page instead of
 * drawing it.
 */
it("lends a page to the conversation's Agent, pauses it off its site, and takes it back", async () => {
  const { press } = await openConversation();
  await openAddress(press, "example.com");
  act(() => host.emit("web-page-state", page("page-1", "https://example.com/", "Example Domain")));
  // The page's own pane, whatever the mock host says its title is after a remount.
  const pane = () => document.querySelector<HTMLElement>(".web-page-pane")!;
  const lend = within(pane()).getByRole("button", { name: "Lend this page to Codex" });
  expect(lend.getAttribute("title")).toMatch(/with your approval each time, unless you always allow example\.com or the conversation is in full access -- on example\.com only/);
  await act(async () => { fireEvent.click(lend); });
  expect(host.invoke).toHaveBeenCalledWith("webPageShare", { page: "page-1", sessionId: "a" });
  expect(within(pane()).getByText("Codex · example.com").closest("[title]")?.getAttribute("title")).toBe("Codex can use this page (example.com)");

  // The host's own state moves with the page: it has left the site.
  host.browserPages = [{ ...host.browserPages[0], url: "https://other.example.org/", shared: { page: "page-1", origin: "https://example.com", suspended: true } }];
  act(() => host.emit("browser-state", host.browserPages[0]));
  expect(within(pane()).getByText("Paused · example.com").closest("[title]")?.getAttribute("title")).toBe("Paused: the page left example.com");
  expect(within(pane()).getByRole("button", { name: "Lend again" })).toBeTruthy();

  // The Agent's own page tab, opened when it browses, points to the lent
  // page rather than drawing it.
  act(() => host.emit("browser-requested", { sessionId: "a" }));
  expect(await screen.findByText(/Paused: the page left/)).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Show that tab" }));
  expect(screen.getByRole("tab", { name: "Example Domain", selected: true })).toBeTruthy();

  fireEvent.click(within(pane()).getByRole("button", { name: "Take the page back" }));
  expect(host.invoke).toHaveBeenCalledWith("webPageUnshare", { page: "page-1" });
  expect(within(pane()).queryByRole("status")).toBeNull();
  expect(await within(pane()).findByRole("button", { name: "Lend this page to Codex" })).toBeTruthy();
});

/**
 * Pointing out an element: chosen on the page, described with
 * the user's note, and added to the message rather than sent.
 */
it("adds an element pointed out on a page to the message, with a note", async () => {
  const { press } = await openConversation();
  const composer = () => screen.getByRole<HTMLTextAreaElement>("textbox", { name: /Ask the agent, paste or drop files…/ });
  fireEvent.change(composer(), { target: { value: "Please fix this:" } });
  await openAddress(press, "example.com");
  const pane = () => document.querySelector<HTMLElement>(".web-page-pane")!;
  host.picked = { tag: "button", role: "button", name: "Save", text: "Save", selector: "#save", url: "https://example.com/settings", title: "Settings" };
  fireEvent.click(within(pane()).getByRole("button", { name: "More" }));
  await act(async () => { fireEvent.click(within(pane()).getByRole("menuitem", { name: /Point out an element/ })); });
  expect(host.invoke).toHaveBeenCalledWith("webPagePick", { page: "page-1" });
  const note = await within(pane()).findByRole("textbox", { name: "What about it? (optional)" });
  expect(within(pane()).getByText("button · Save")).toBeTruthy();
  fireEvent.change(note, { target: { value: "it overlaps the footer" } });
  fireEvent.submit(note.closest("form")!);
  expect(composer().value).toBe("Please fix this:\nThe button \"Save\" on https://example.com/settings (selector `#save`): it overlaps the footer");
  expect(host.invoke.mock.calls.some(([command]) => command === "turn.start")).toBe(false);
  expect(within(pane()).queryByRole("textbox", { name: "What about it? (optional)" })).toBeNull();

  // Giving up leaves the message as it was.
  host.picked = null;
  fireEvent.click(within(pane()).getByRole("button", { name: "More" }));
  await act(async () => { fireEvent.click(within(pane()).getByRole("menuitem", { name: /Point out an element/ })); });
  expect(within(pane()).queryByRole("textbox", { name: "What about it? (optional)" })).toBeNull();
  expect(composer().value).toBe("Please fix this:\nThe button \"Save\" on https://example.com/settings (selector `#save`): it overlaps the footer");
});

/**
 * One browser, not two: a new tab no longer offers
 * "Browser" beside its own address box. The Agent's page is a tab of its own,
 * named for it, that opens when the Agent browses; the user's pages are lent
 * to it from their tabs.
 */
it("offers no second browser: the Agent's page is its own tab, opened when it browses", async () => {
  const { press } = await openConversation();
  press("B");
  const newTab = await screen.findByRole("region", { name: "New tab" });
  expect(within(newTab).queryByRole("button", { name: /^Browser/ })).toBeNull();
  act(() => host.emit("browser-requested", { sessionId: "a" }));
  await waitFor(() => expect(screen.getByRole("tab", { name: "Codex's page", selected: true })).toBeTruthy());
  expect(await screen.findByText(/Pages Codex opens with its browser tools show here/)).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Open page" })).toBeNull();
});

/**
 * The browser's own settings, as Claude desktop's browser menu has them: a link in a conversation opens as a page beside it,
 * cookies can be kept only until quit, and the sites the Agent is always
 * allowed on are listed in Settings, each removable.
 */
it("follows a link in the conversation to a page beside it, as the browser's setting says", async () => {
  const events: SessionEvent[] = [
    { sessionId: "a", seq: 1, turnId: "t1", event: { type: "turn_started", prompt: "Where are the docs?", attachments: [] } },
    { sessionId: "a", seq: 2, turnId: "t1", event: { type: "agent_message_chunk", text: "Read [the guide](https://docs.example.com/guide)." } },
    { sessionId: "a", seq: 3, turnId: "t1", event: { type: "turn_completed", status: "completed", stop_reason: "end_turn" } },
  ];
  const base = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method: string, params: unknown) => {
    if (method === "session.open") return { ...opened, snapshot: { ...opened.snapshot, seq: 3, turns: [{ turnId: "t1", status: "completed" }] } };
    if (method === "session.events") return { events, hasMore: false, snapshotSeq: 3, compactedPrefixOmitted: false };
    return base(method, params);
  });
  await openConversation();
  const link = await screen.findByRole("link", { name: "the guide" });
  await act(async () => { expect(fireEvent.click(link)).toBe(false); });
  expect(host.invoke).toHaveBeenCalledWith("webPageOpen", { url: "https://docs.example.com/guide" });
  await waitFor(() => expect(document.querySelector(".web-page-pane")).toBeTruthy());

  // Switched off in the page's menu: the person's own browser has it again.
  const pane = document.querySelector<HTMLElement>(".web-page-pane")!;
  fireEvent.click(within(pane).getByRole("button", { name: "More" }));
  const links = within(pane).getByRole("menuitemcheckbox", { name: "Open links in conversations here" });
  expect(links.getAttribute("aria-checked")).toBe("true");
  await act(async () => { fireEvent.click(links); });
  expect(host.invoke).toHaveBeenCalledWith("setWebBrowserSettings", { linksInPanel: false });
  host.invoke.mockClear();
  expect(fireEvent.click(link)).toBe(true);
  expect(host.invoke).not.toHaveBeenCalledWith("webPageOpen", expect.anything());
});

it("keeps cookies until quit from a page's menu, and lists the Agent's sites in Settings", async () => {
  const { press } = await openConversation();
  await openAddress(press, "example.com");
  const pane = screen.getByRole("region", { name: "example.com" });
  fireEvent.click(within(pane).getByRole("button", { name: "More" }));
  const cookies = within(pane).getByRole("menuitemcheckbox", { name: "Keep cookies only until quit" });
  expect(cookies.getAttribute("aria-checked")).toBe("false");
  await act(async () => { fireEvent.click(cookies); });
  expect(host.invoke).toHaveBeenCalledWith("setWebBrowserSettings", { cookiesUntilQuit: true });
  expect(cookies.getAttribute("aria-checked")).toBe("true");

  fireEvent.click(within(pane).getByRole("menuitem", { name: "Sites the Agent may use…" }));
  const card = (await screen.findByRole("heading", { name: "Built-in browser" })).closest("section")!;
  expect((within(card).getByRole("checkbox", { name: "Keep cookies only until quit" }) as HTMLInputElement).checked).toBe(true);
  expect(within(within(card).getByRole("list", { name: "Sites the Agent may use" })).getByText("https://github.com")).toBeTruthy();
  await act(async () => { fireEvent.click(within(card).getByRole("button", { name: "Remove https://github.com" })); });
  expect(host.invoke).toHaveBeenCalledWith("setWebBrowserSettings", { agentSites: [] });
  expect(within(card).getByText("None yet.")).toBeTruthy();
});
