// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import type { PaneRect } from "./desktopHostContract";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { CreateSessionResponse } from "./generated/CreateSessionResponse";
import type { DurableSession } from "./generated/DurableSession";
import type { GetDurableStateResponse } from "./generated/GetDurableStateResponse";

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

// The host as far as a web app tab needs it: where its page is put, and the
// shortcuts a page hands back.
const host = vi.hoisted(() => ({ bounds: [] as (PaneRect | null)[], listeners: new Map<string, (payload: unknown) => void>() }));
vi.mock("./desktopHost", async (original) => {
  const actual = await original<typeof import("./desktopHost")>();
  return {
    ...actual,
    listenHost: vi.fn(async (event: string, handler: (payload: unknown) => void) => {
      host.listeners.set(event, handler);
      return () => { if (host.listeners.get(event) === handler) host.listeners.delete(event); };
    }),
    invokeHost: vi.fn(async (command: string, payload: { app: string; bounds?: PaneRect | null }) => {
      if (command === "webAppSetBounds") host.bounds.push(payload.bounds ?? null);
      if (command.startsWith("webApp")) return { app: payload.app, url: "https://chatgpt.com/", title: "ChatGPT", loading: false, canGoBack: false, canGoForward: false };
      return actual.invokeHost(command as never, payload as never);
    }),
  };
});

const codex: AgentDescriptor = { id: "codex", name: "Codex", available: true, capabilities: [], models: [], reasoningEfforts: [] };
const saved = (id: string): DurableSession => ({ sessionId: id, workspaceRoot: "alpha", workspacePath: "/projects/alpha", agent: "codex", agentVersion: "test", transport: "native", title: `Conversation ${id}`, favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: id === "a" ? 3 : 2 });
const opened = (id: string): CreateSessionResponse => ({
  agent: { id: "codex", name: "Codex", version: "test", protocolVersion: 1 }, openedExisting: true, nativeResumed: true, interruptedTurn: false, pendingApprovalsDropped: false,
  snapshot: { sessionId: id, workspaceRoot: "alpha", workspacePath: "/projects/alpha", transport: "native", runtime: "ready", seq: 0, configOptions: [], commands: [], turns: [], acceptsImagePrompts: true },
});

// jsdom lays nothing out. A page is placed only where its element is shown, so
// an element is shown unless something around it is hidden.
const offsetParent = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "offsetParent")!;
const RECT = { x: 600, y: 80, width: 480, height: 600, top: 80, left: 600, right: 1080, bottom: 680, toJSON: () => ({}) };

beforeEach(() => {
  localStorage.clear();
  // A bookmark of ChatGPT on the new tab: it opens as the app's own tab.
  localStorage.setItem("synchord.desktop.bookmarks.v1", JSON.stringify({ schemaVersion: 1, bookmarks: [{ id: "chatgpt", title: "ChatGPT", url: "https://chatgpt.com/" }] }));
  vi.clearAllMocks();
  host.bounds.length = 0;
  host.listeners.clear();
  Object.defineProperty(HTMLElement.prototype, "offsetParent", { configurable: true, get(this: HTMLElement) { return this.closest("[hidden]") ? null : this.parentElement; } });
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(RECT as DOMRect);
  const state: GetDurableStateResponse = {
    schemaVersion: 1,
    settings: { preferredAgent: "codex", hiddenBuiltinAgents: [], builtinAgentOrder: ["codex", "claude", "antigravity", "grok", "muse"] },
    projects: [{ workspaceRoot: "alpha", workspacePath: "/projects/alpha", lastOpenedAtUnixMs: 2 }],
    sessions: [saved("a"), saved("b")],
  };
  api.connect.mockResolvedValue({ protocolVersion: 1 });
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    if (method === "agent.list") return { agents: [codex] };
    if (method === "state.snapshot") return state;
    if (method === "session.open") return opened(String(params.sessionId));
    if (method === "session.events") return { events: [], hasMore: false, snapshotSeq: 0, compactedPrefixOmitted: false };
    if (method === "session.focus") return {};
    if (method === "git.status") return { repository: false, revision: "fixture", changes: [] };
    if (method === "workspace.listDirectory") return { entries: [] };
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "review.list") return { reviews: [] };
    throw new Error(`Unexpected test RPC: ${method}`);
  });
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  Object.defineProperty(HTMLElement.prototype, "offsetParent", offsetParent);
});

const composer = () => screen.getByRole<HTMLTextAreaElement>("textbox", { name: /Ask the agent, paste or drop files…/ });
const tabs = () => screen.getAllByRole("tab").filter((tab) => tab.closest(".dock-tabs")).map((tab) => tab.textContent);

async function openConversation(id = "a") {
  const { container } = render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(screen.getByRole("button", { name: new RegExp(`Conversation ${id}.*Codex`) }));
  await waitFor(() => expect(composer().disabled).toBe(false));
  const shell = container.querySelector<HTMLElement>(".workbench-shell")!;
  const press = (key: string) => fireEvent.keyDown(shell, { key, ctrlKey: true, shiftKey: true });
  return { shell, press };
}

async function openChatGpt(press: (key: string) => void) {
  press("B");
  fireEvent.click(within(await screen.findByRole("region", { name: "New tab" })).getByRole("button", { name: /^ChatGPT/ }));
  await waitFor(() => expect(host.bounds.at(-1)).toEqual({ x: 600, y: 80, width: 480, height: 600 }));
}

/**
 * The full view is Codex's: the panel over the whole workbench, the
 * conversation its first tab, and the composer kept under a tab so the
 * conversation goes on. File focus was the same thing for files alone.
 */
it("lays the panel's tab over the workbench with Ctrl+Shift+F, keeping the conversation as its first tab", async () => {
  const { shell, press } = await openConversation();
  await openChatGpt(press);
  fireEvent.change(composer(), { target: { value: "keep this draft" } });

  press("F");
  expect(shell.classList).toContain("full-view");
  expect(shell.classList).toContain("full-view-panel");
  expect(tabs()).toEqual(["Conversation", "ChatGPT"]);
  expect(screen.getByRole("tab", { name: "ChatGPT", selected: true })).toBeTruthy();
  // The conversation's tab is the way back to it, not a tab to close.
  expect(screen.queryByRole("button", { name: "Close Conversation" })).toBeNull();
  expect(screen.getByRole("button", { name: "Side by side (Ctrl+Shift+F)" }).getAttribute("aria-pressed")).toBe("true");
  expect(composer().value).toBe("keep this draft");

  // The conversation's tab shows it and puts the page away, keeping it.
  fireEvent.click(screen.getByRole("tab", { name: "Conversation" }));
  expect(shell.classList).toContain("full-view-conversation");
  expect(screen.getByRole("tabpanel", { hidden: true }).hidden).toBe(true);
  await waitFor(() => expect(host.bounds.at(-1)).toBeNull());
  fireEvent.click(screen.getByRole("tab", { name: "ChatGPT" }));
  expect(shell.classList).toContain("full-view-panel");
  await waitFor(() => expect(host.bounds.at(-1)).not.toBeNull());

  fireEvent.click(screen.getByRole("button", { name: "Side by side (Ctrl+Shift+F)" }));
  expect(shell.classList).not.toContain("full-view");
  expect(tabs()).toEqual(["ChatGPT"]);
  expect(screen.getByRole("tab", { name: "ChatGPT", selected: true })).toBeTruthy();
  expect(composer().value).toBe("keep this draft");
});

it("opens the closed panel on its tab in the full view", async () => {
  const { shell, press } = await openConversation();
  expect(shell.classList).toContain("right-rail-collapsed");
  press("F");
  expect(shell.classList).toContain("full-view-panel");
  expect(shell.classList).not.toContain("right-rail-collapsed");
  // The panel's first page.
  expect(screen.getByRole("tab", { name: "New tab", selected: true })).toBeTruthy();
  press("F");
  // Side by side again, the panel still open beside the conversation.
  expect(shell.classList).not.toContain("full-view");
  expect(shell.classList).not.toContain("right-rail-collapsed");
});

it("shows the page for a new conversation on the conversation's tab, and closes the panel for another as side by side", async () => {
  const { shell, press } = await openConversation();
  const header = within(shell.querySelector<HTMLElement>(".workbench-header")!);
  press("F");
  expect(shell.classList).toContain("full-view-panel");
  // From the sidebar: the header repeats its button only while the sidebar is away.
  fireEvent.click(shell.querySelector<HTMLButtonElement>(".navigation-new-session")!);
  expect(shell.classList).toContain("full-view-conversation");
  expect(await screen.findByRole("region", { name: "New session" })).toBeTruthy();
  fireEvent.click(screen.getByRole("tab", { name: "New tab" }));
  expect(shell.classList).toContain("full-view-panel");
  // Another conversation opens with the panel closed, as it does side by
  // side; the panel comes back in the view it was left in.
  fireEvent.click(screen.getByRole("button", { name: /Conversation b.*Codex/ }));
  await waitFor(() => expect(shell.classList).toContain("right-rail-collapsed"));
  expect(shell.classList).not.toContain("full-view");
  fireEvent.click(header.getByRole("button", { name: "Show panel" }));
  expect(shell.classList).toContain("full-view-panel");
});

it("takes the panel's shortcuts from a page that has the keyboard", async () => {
  const { shell, press } = await openConversation();
  await openChatGpt(press);
  const handBack = host.listeners.get("panel-shortcut")!;
  act(() => handBack("full-view"));
  expect(shell.classList).toContain("full-view-panel");
  act(() => handBack("full-view"));
  expect(shell.classList).not.toContain("full-view");
  act(() => handBack("new-tab"));
  expect(await screen.findByRole("region", { name: "New tab" })).toBeTruthy();
});

/**
 * A page the host draws is above the whole document. In the full view the
 * composer sits over the bottom of the tab and its menus open upward, onto
 * the page, so the page steps aside while one is open.
 */
it("puts a page away while a composer menu is open over it in the full view", async () => {
  const { press } = await openConversation();
  await openChatGpt(press);
  const usage = screen.getByRole("button", { name: "Plan usage" });
  // Beside the conversation the menu opens over the conversation, not the page.
  fireEvent.click(usage);
  expect(usage.getAttribute("aria-expanded")).toBe("true");
  await new Promise((settle) => setTimeout(settle, 20));
  expect(host.bounds.at(-1)).not.toBeNull();
  fireEvent.click(usage);

  press("F");
  fireEvent.click(usage);
  await waitFor(() => expect(host.bounds.at(-1)).toBeNull());
  fireEvent.click(usage);
  await waitFor(() => expect(host.bounds.at(-1)).not.toBeNull());
});
