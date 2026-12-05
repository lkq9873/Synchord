// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { DurableSession } from "./generated/DurableSession";
import type { GetDurableStateResponse } from "./generated/GetDurableStateResponse";

// The sidebar: sections first in their order, filing from a row's menu, by
// choosing several, and by dragging; an older service's sidebar unchanged.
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

const codex: AgentDescriptor = { id: "codex", name: "Codex", available: true, capabilities: [], models: [], reasoningEfforts: [] };
function saved(id: string, root: string, extra: Partial<DurableSession> = {}): DurableSession {
  const path = root === "a" ? "/projects/alpha" : "/projects/beta";
  return { sessionId: id, workspaceRoot: root, workspacePath: path, projectId: root, agent: "codex", agentVersion: "test", transport: "native", title: `Talk ${id}`, favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 2, ...extra };
}

let state: GetDurableStateResponse;
let refuse: string | undefined;

function file(session: DurableSession, params: Record<string, unknown>): DurableSession {
  const next = { ...session };
  if (typeof params.projectId === "string") next.projectId = params.projectId;
  if (params.clearSection) { next.sectionId = undefined; next.sectionPosition = undefined; }
  if (typeof params.sectionId === "string" && next.sectionId !== params.sectionId) {
    next.sectionId = params.sectionId;
    next.sectionPosition = state.sessions.filter((other) => other.sectionId === params.sectionId).length;
  }
  if (typeof params.archived === "boolean") next.archived = params.archived;
  return next;
}
const put = (updated: DurableSession) => { state = { ...state, sessions: state.sessions.map((session) => session.sessionId === updated.sessionId ? updated : session) }; return updated; };

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  refuse = undefined;
  state = { schemaVersion: 1, settings: { preferredAgent: "codex", hiddenBuiltinAgents: [], builtinAgentOrder: ["codex", "claude", "antigravity", "grok", "muse"] },
    projects: [{ workspaceRoot: "a", workspacePath: "/projects/alpha", lastOpenedAtUnixMs: 2 }, { workspaceRoot: "b", workspacePath: "/projects/beta", lastOpenedAtUnixMs: 1 }],
    sections: [{ id: "later", name: "Later", position: 1 }, { id: "lanes", name: "Lanes", position: 0 }],
    sessions: [
      saved("one", "a", { sectionId: "lanes", sectionPosition: 1 }),
      saved("two", "b", { sectionId: "lanes", sectionPosition: 0 }),
      saved("three", "a"),
      saved("four", "a", { projectId: "b" }),
      saved("five", "b"),
    ],
  };
  api.connect.mockResolvedValue({ protocolVersion: 1 });
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    if (method === "agent.list") return { agents: [codex] };
    if (method === "state.snapshot") return state;
    if (method === "session.update") return put(file(state.sessions.find((session) => session.sessionId === params.sessionId)!, params));
    if (method === "session.batchUpdate") {
      return { results: (params.sessionIds as string[]).map((sessionId) => sessionId === refuse
        ? { sessionId, succeeded: false, error: "durable session not found" }
        : { sessionId, succeeded: true, session: put(file(state.sessions.find((session) => session.sessionId === sessionId)!, params)) }) };
    }
    if (method === "sidebar.createSection") {
      const section = { id: "new", name: String(params.name), position: state.sections!.length };
      state = { ...state, sections: [...state.sections!, section] };
      return { section, sections: state.sections };
    }
    if (method === "sidebar.renameSection") {
      state = { ...state, sections: state.sections!.map((section) => section.id === params.sectionId ? { ...section, name: String(params.name) } : section) };
      return { sections: state.sections };
    }
    if (method === "sidebar.deleteSection") {
      state = { ...state, sections: state.sections!.filter((section) => section.id !== params.sectionId).map((section, position) => ({ ...section, position })) };
      return { sections: state.sections };
    }
    if (method === "sidebar.reorderSections") {
      const ids = params.sectionIds as string[];
      state = { ...state, sections: ids.map((id, position) => ({ ...state.sections!.find((section) => section.id === id)!, position })) };
      return { sections: state.sections };
    }
    if (method === "sidebar.reorderSectionSessions") {
      const ids = params.sessionIds as string[];
      return { sessions: ids.map((id, position) => put({ ...state.sessions.find((session) => session.sessionId === id)!, sectionPosition: position })) };
    }
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    throw new Error(`Unexpected test RPC: ${method}`);
  });
});
afterEach(cleanup);

async function connected() {
  await screen.findByRole("button", { name: "Open without a message" });
}
const heading = (name: string) => screen.getByRole("button", { name: new RegExp(`^${name}\\d`) });
const group = (name: string) => heading(name).closest("section")!;
const row = (id: string) => screen.getByRole("button", { name: new RegExp(`^Talk ${id}`) }).closest(".session-row") as HTMLElement;
const rowsIn = (name: string) => within(group(name)).queryAllByRole("button", { name: /^Talk / }).map((button) => button.querySelector("strong")?.textContent?.replace("Talk ", ""));

function transfer() {
  const data = new Map<string, string>();
  return {
    effectAllowed: "", dropEffect: "",
    get types() { return [...data.keys()]; },
    setData: (type: string, value: string) => { data.set(type, value); },
    getData: (type: string) => data.get(type) ?? "",
  };
}

it("leads the list with the sections in their order, each row saying its project", async () => {
  render(<App />);
  await connected();
  await screen.findByRole("button", { name: /^Lanes2/ });
  const headings = screen.getAllByRole("button", { name: /^(Lanes|Later|alpha|beta)\d/ }).map((button) => button.textContent?.replace(/\d+$/, ""));
  expect(headings.slice(0, 2)).toEqual(["Lanes", "Later"]);
  expect(rowsIn("Lanes")).toEqual(["two", "one"]);
  // Its project said on hover; the row stays one line.
  const hover = (id: string) => row(id).querySelector(".session-open")?.getAttribute("title") ?? "";
  expect(hover("two").split("\n").at(-1)).toBe("beta");
  expect(within(group("Later")).getByText(/Drag conversations here/)).toBeTruthy();
  // Listed under beta while it runs in alpha: the row says where it runs.
  expect(rowsIn("beta")).toEqual(expect.arrayContaining(["four", "five"]));
  expect(hover("four").split("\n").at(-1)).toBe("runs in alpha");
  expect(rowsIn("alpha")).toEqual(["three"]);
});

it("files one conversation from its menu, and a new section with it", async () => {
  render(<App />);
  await connected();
  fireEvent.click(await screen.findByRole("button", { name: "Session actions for Talk three" }));
  fireEvent.click(screen.getByRole("button", { name: "Move to section" }));
  fireEvent.click(screen.getByRole("button", { name: "Later" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.update", { sessionId: "three", sectionId: "later" }));
  await waitFor(() => expect(rowsIn("Later")).toEqual(["three"]));

  fireEvent.click(screen.getByRole("button", { name: "Session actions for Talk five" }));
  fireEvent.click(screen.getByRole("button", { name: "Move to section" }));
  fireEvent.click(screen.getByRole("button", { name: "New section…" }));
  const dialog = screen.getByRole("dialog", { name: "New section" });
  fireEvent.click(within(dialog).getByRole("button", { name: "Create" }));
  expect(within(dialog).getByRole("alert").textContent).toBe("Give it a name.");
  fireEvent.change(within(dialog).getByRole("textbox"), { target: { value: "Review" } });
  fireEvent.click(within(dialog).getByRole("button", { name: "Create" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.update", { sessionId: "five", sectionId: "new" }));
  expect(api.call).toHaveBeenCalledWith("sidebar.createSection", { name: "Review" });
  await waitFor(() => expect(rowsIn("Review")).toEqual(["five"]));

  fireEvent.click(screen.getByRole("button", { name: "Session actions for Talk four" }));
  fireEvent.click(screen.getByRole("button", { name: "Move to project" }));
  fireEvent.click(within(document.querySelector<HTMLElement>(".session-menu-panel.floating")!).getByRole("button", { name: "alpha" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.update", { sessionId: "four", projectId: "a" }));
  await waitFor(() => expect(rowsIn("alpha")).toEqual(["four"]));
});

it("moves a row within its section from the menu, the order sent whole", async () => {
  render(<App />);
  await connected();
  fireEvent.click(await screen.findByRole("button", { name: "Session actions for Talk two" }));
  expect(screen.queryByRole("button", { name: "Move up" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Move down" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("sidebar.reorderSectionSessions", { sectionId: "lanes", sessionIds: ["one", "two"] }));
  await waitFor(() => expect(rowsIn("Lanes")).toEqual(["one", "two"]));
});

it("chooses several with Ctrl and Shift and files them together, naming one that was not", async () => {
  render(<App />);
  await connected();
  await screen.findByRole("button", { name: /^Talk three/ });
  fireEvent.click(screen.getByRole("button", { name: /^Talk three/ }), { ctrlKey: true });
  fireEvent.click(screen.getByRole("button", { name: /^Talk five/ }), { shiftKey: true });
  // Choosing opens nothing.
  expect(api.call).not.toHaveBeenCalledWith("session.open", expect.anything());
  const bar = screen.getByRole("toolbar", { name: "3 selected" });
  expect(row("four").className).toContain("is-chosen");
  expect(within(row("four")).getByText("chosen")).toBeTruthy();
  refuse = "four";
  fireEvent.click(within(bar).getByRole("button", { name: "Archive" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.batchUpdate", { sessionIds: ["three", "four", "five"], archived: true }));
  const notice = await screen.findByRole("status");
  expect(notice.textContent).toContain("2 of 3 filed.");
  expect(notice.textContent).toContain("“Talk four”: it is no longer saved");
  // The one not filed stays chosen, and Escape puts the choice away.
  await screen.findByRole("toolbar", { name: "1 selected" });
  expect(row("four").className).toContain("is-chosen");
  fireEvent.keyDown(window, { key: "Escape" });
  await waitFor(() => expect(screen.queryByRole("toolbar")).toBeNull());
});

it("files by dragging: onto a section, before a row in it, and back under a project", async () => {
  render(<App />);
  await connected();
  await screen.findByRole("button", { name: /^Talk three/ });
  let data = transfer();
  fireEvent.dragStart(row("three"), { dataTransfer: data });
  fireEvent.dragOver(group("Later"), { dataTransfer: data });
  expect(group("Later").className).toContain("drop-over");
  fireEvent.drop(group("Later"), { dataTransfer: data });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.update", { sessionId: "three", sectionId: "later" }));

  data = transfer();
  fireEvent.dragStart(row("five"), { dataTransfer: data });
  fireEvent.dragOver(row("one"), { dataTransfer: data });
  expect(row("one").className).toContain("drop-before");
  fireEvent.drop(row("one"), { dataTransfer: data });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("sidebar.reorderSectionSessions", { sectionId: "lanes", sessionIds: ["two", "five", "one"] }));
  expect(api.call).toHaveBeenCalledWith("session.update", { sessionId: "five", sectionId: "lanes" });

  data = transfer();
  fireEvent.dragStart(row("two"), { dataTransfer: data });
  fireEvent.drop(group("alpha"), { dataTransfer: data });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.update", { sessionId: "two", projectId: "a", clearSection: true }));
});

it("renames, reorders and removes a section from its heading", async () => {
  render(<App />);
  await connected();
  fireEvent.click(await screen.findByRole("button", { name: "Rename Later" }));
  const dialog = screen.getByRole("dialog", { name: "Rename section" });
  fireEvent.change(within(dialog).getByRole("textbox"), { target: { value: "Lanes" } });
  fireEvent.click(within(dialog).getByRole("button", { name: "Save" }));
  expect(within(dialog).getByRole("alert").textContent).toBe("Another section has that name.");
  fireEvent.change(within(dialog).getByRole("textbox"), { target: { value: "Someday" } });
  fireEvent.click(within(dialog).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("sidebar.renameSection", { sectionId: "later", name: "Someday" }));

  fireEvent.keyDown(await screen.findByRole("button", { name: /^Someday0/ }), { key: "ArrowUp", altKey: true });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("sidebar.reorderSections", { sectionIds: ["later", "lanes"] }));

  fireEvent.click(screen.getByRole("button", { name: "Delete the section Lanes" }));
  const confirm = screen.getByRole("alertdialog", { name: "Delete the section “Lanes”?" });
  expect(confirm.textContent).toContain("Its 2 conversations go back under their projects; none is deleted.");
  fireEvent.click(within(confirm).getByRole("button", { name: "Delete section" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("sidebar.deleteSection", { sectionId: "lanes" }));
  await waitFor(() => expect(rowsIn("beta")).toEqual(expect.arrayContaining(["two"])));
});

it("keeps an older service's sidebar as it was: no sections, no filing", async () => {
  state = { ...state, sections: undefined, sessions: state.sessions.map(({ projectId: _project, sectionId: _section, sectionPosition: _place, ...rest }) => rest) };
  render(<App />);
  await connected();
  fireEvent.click(await screen.findByRole("button", { name: "Session actions for Talk one" }));
  expect(screen.queryByRole("button", { name: "Move to section" })).toBeNull();
  expect(screen.queryByRole("button", { name: /^Lanes\d/ })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: /^Talk three/ }), { ctrlKey: true });
  expect(screen.queryByRole("toolbar")).toBeNull();
});
