// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { DurableSession } from "./generated/DurableSession";
import type { GetDurableStateResponse } from "./generated/GetDurableStateResponse";

const api = vi.hoisted(() => ({ call: vi.fn(), connect: vi.fn(), pick: vi.fn() }));
vi.mock("./rpc", async (original) => ({
  ...await original<typeof import("./rpc")>(),
  callAgentd: api.call,
  connectAgentd: api.connect,
  disconnectAgentd: vi.fn().mockResolvedValue(undefined),
  pickWorkspacePath: api.pick,
  listenAgentd: vi.fn().mockResolvedValue(() => undefined),
  listenCompanionOpenSession: vi.fn().mockResolvedValue(() => undefined),
  listenCompanionRequests: vi.fn().mockResolvedValue(() => undefined),
  probeWslHost: vi.fn().mockResolvedValue({ hostKind: "native", presence: "available", distros: [], agentd: { status: "found" }, embedded: { available: false } }),
}));

const codex = (models: string[]): AgentDescriptor => ({ id: "codex", name: "Codex", available: true, capabilities: ["model_selection"], models, reasoningEfforts: [] });
function saved(id: string, path: string): DurableSession {
  return { sessionId: id, workspaceRoot: path, workspacePath: path, agent: "codex", agentVersion: "test", transport: "native", title: `Conversation ${id}`, favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 2 };
}

let state: GetDurableStateResponse;
let listings: unknown[];
let refuseDelete: string | undefined;
let deleteWarnings: string[];

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  listings = [];
  refuseDelete = undefined;
  deleteWarnings = [];
  state = { schemaVersion: 1, settings: { preferredAgent: "codex", hiddenBuiltinAgents: [], builtinAgentOrder: ["codex", "claude", "antigravity", "grok", "muse"] },
    projects: [{ workspaceRoot: "a", workspacePath: "/projects/alpha", lastOpenedAtUnixMs: 2 }, { workspaceRoot: "b", workspacePath: "/projects/beta", lastOpenedAtUnixMs: 1 }],
    sessions: [saved("a", "/projects/alpha")],
  };
  api.connect.mockResolvedValue({ protocolVersion: 1 });
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    if (method === "agent.list") {
      listings.push(params);
      return params.cached ? { agents: [codex(["saved-model"])], cachedAtUnixMs: 5 } : { agents: [codex(["fresh-model"])] };
    }
    if (method === "state.snapshot") return state;
    if (method === "project.add") {
      const project = { workspaceRoot: "g", workspacePath: String(params.workspacePath), lastOpenedAtUnixMs: 3 };
      state = { ...state, projects: [project, ...state.projects] };
      return { project };
    }
    if (method === "project.update") {
      const project = { ...state.projects.find((item) => item.workspaceRoot === params.workspaceRoot)!, name: String(params.name), folders: params.folders as string[] };
      state = { ...state, projects: state.projects.map((item) => item.workspaceRoot === project.workspaceRoot ? project : item) };
      return { project };
    }
    if (method === "session.delete") {
      if (params.sessionId === refuseDelete) throw new Error("session store is busy");
      state = { ...state, sessions: state.sessions.filter((item) => item.sessionId !== params.sessionId) };
      return { deleted: true, ...(deleteWarnings.length > 0 ? { warnings: deleteWarnings } : {}) };
    }
    if (method === "project.remove") {
      state = { ...state, projects: state.projects.filter((project) => project.workspacePath !== params.workspacePath) };
      return { removed: true };
    }
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "terminal.closeWorkspace") return {};
    throw new Error(`Unexpected test RPC: ${method}`);
  });
});
afterEach(cleanup);

async function connected() {
  await screen.findByRole("button", { name: "Open without a message" });
}


/** The row above the composer: the Agent, the folder (whose chip opens the projects) and its branch. */
const placeRow = (page: HTMLElement) => page.querySelector<HTMLElement>(".new-conversation-place-row")!;

it("opens on the saved discovery and takes the new one when it answers", async () => {
  render(<App />);
  await connected();
  await waitFor(() => expect(listings).toEqual([{ cached: true }, {}]));
});

it("asks every Agent at once when the service has no saved discovery", async () => {
  const answer = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => (
    method === "agent.list" ? (listings.push(params), { agents: [codex(["fresh-model"])] }) : answer(method, params)
  ));
  render(<App />);
  await connected();
  await act(async () => { await new Promise((resolve) => setTimeout(resolve, 20)); });
  expect(listings).toEqual([{ cached: true }]);
});

it("adds a folder chosen on the New project card as a project and opens a conversation in it", async () => {
  // One service, on Linux: its folders are browsed in the card, as the service lists them.
  const answer = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => method !== "folder.list" ? answer(method, params)
    : params.path === "/projects/gamma"
      ? { path: "/projects/gamma", parent: "/projects", folders: [], truncated: false }
      : { path: "/projects", parent: "/", folders: [{ name: "gamma", path: "/projects/gamma", hidden: false }], truncated: false });
  render(<App />);
  await connected();
  fireEvent.click(screen.getByRole("button", { name: "New project" }));
  const card = screen.getByRole("dialog", { name: "New project" });
  fireEvent.click(within(card).getByRole("button", { name: "Add folder" }));
  fireEvent.click(await within(card).findByRole("button", { name: "gamma" }));
  await within(card).findByText("No folders here.");
  fireEvent.click(within(card).getByRole("button", { name: "Use this folder" }));
  fireEvent.click(within(card).getByRole("button", { name: "Create project" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("project.add", { workspacePath: "/projects/gamma" }));
  expect(api.pick).not.toHaveBeenCalled();
  expect(screen.queryByRole("dialog", { name: "New project" })).toBeNull();
  // Listed before it has a conversation, and chosen for the next one.
  expect(await screen.findByRole("button", { name: /New conversation in gamma/ })).toBeTruthy();
  const composer = screen.getByRole("region", { name: /New session/ });
  expect(within(placeRow(composer)).getByRole("button", { expanded: false, name: /gamma/ })).toBeTruthy();
});

it("takes a project without conversations off the list, leaving the rest", async () => {
  render(<App />);
  await connected();
  fireEvent.click(await screen.findByRole("button", { name: "Take beta off the list; the folder stays" }));
  // Nothing to delete with it, so nothing to confirm.
  expect(screen.queryByRole("dialog")).toBeNull();
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("project.remove", { workspacePath: "/projects/beta" }));
  await waitFor(() => expect(screen.queryByRole("button", { name: /New conversation in beta/ })).toBeNull());
  expect(screen.getByRole("button", { name: /New conversation in alpha/ })).toBeTruthy();
});

it("asks for a folder on a first run instead of starting in one of its own", async () => {
  state = { ...state, projects: [], sessions: [] };
  render(<App />);
  await connected();
  const composer = screen.getByRole("region", { name: /New session/ });
  expect(within(placeRow(composer)).getByRole("button", { name: /Choose a project folder/ })).toBeTruthy();
  // Said before anything is tried, pointing at the folder chip above: no way of its own beside it.
  const reminder = within(composer).getByRole("status");
  expect(reminder.textContent).toBe("Choose a project folder above first: your Agent works inside it.");
  expect(within(reminder).queryByRole("button")).toBeNull();
  fireEvent.change(within(composer).getByRole("textbox", { name: /Describe a task/ }), { target: { value: "Start" } });
  expect(api.call.mock.calls.some(([method]) => method === "session.create")).toBe(false);
});

/**
 * Send, New session and Ctrl+N did nothing on a first run, with no word why. Each now says what is missing, again.
 */
it("says what is missing when asked to start without a workspace, and fixes it from there", async () => {
  state = { ...state, projects: [], sessions: [] };
  render(<App />);
  await connected();
  const composer = screen.getByRole("region", { name: /New session/ });
  fireEvent.change(within(composer).getByRole("textbox", { name: /Describe a task/ }), { target: { value: "Start" } });
  const send = within(composer).getByRole("button", { name: "Send prompt" }) as HTMLButtonElement;
  expect(send.disabled).toBe(false);
  expect(within(composer).getByRole("status").hasAttribute("data-nudged")).toBe(false);
  fireEvent.click(send);
  expect(within(composer).getByRole("status").hasAttribute("data-nudged")).toBe(true);
  fireEvent.click(screen.getAllByRole("button", { name: /^New session/ })[0]);
  fireEvent.keyDown(window, { key: "n", ctrlKey: true });
  expect(api.call.mock.calls.some(([method]) => method === "session.create")).toBe(false);
  // The folder chip above: its New project card makes one, chosen at once.
  const answer = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => method !== "folder.list" ? answer(method, params)
    : params.path === "/projects/gamma"
      ? { path: "/projects/gamma", parent: "/projects", folders: [], truncated: false }
      : { path: "/projects", parent: "/", folders: [{ name: "gamma", path: "/projects/gamma", hidden: false }], truncated: false });
  fireEvent.click(within(placeRow(composer)).getByRole("button", { name: /Choose a project folder/ }));
  fireEvent.click(within(placeRow(composer)).getByRole("button", { name: "New project" }));
  const card = screen.getByRole("dialog", { name: "New project" });
  fireEvent.click(within(card).getByRole("button", { name: "Add folder" }));
  fireEvent.click(await within(card).findByRole("button", { name: "gamma" }));
  await within(card).findByText("No folders here.");
  fireEvent.click(within(card).getByRole("button", { name: "Use this folder" }));
  fireEvent.click(within(card).getByRole("button", { name: "Create project" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("project.add", { workspacePath: "/projects/gamma" }));
  await waitFor(() => expect(within(composer).queryByText(/Choose a project folder above first/)).toBeNull());
  expect(within(placeRow(composer)).getByRole("button", { name: /gamma/ })).toBeTruthy();
});

// A listed project whose folder was deleted (2026-11-21: Claude Code's options read
// "No such file or directory (os error 2)" in red): said plainly, with the way off.
it("says a project's folder is not there any more instead of an Agent's error, and asks nothing of it", async () => {
  const answer = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => method === "folder.list" && params.path === "/projects/alpha"
    ? Promise.reject(new Error("Cannot open /projects/alpha: No such file or directory (os error 2)"))
    : answer(method, params));
  render(<App />);
  await connected();
  const composer = screen.getByRole("region", { name: /New session/ });
  const status = await within(composer).findByRole("status");
  await waitFor(() => expect(status.textContent).toContain("This project's folder is not there any more: /projects/alpha"));
  expect(within(status).getByRole("button", { name: "Take it off the list" })).toBeTruthy();
  // Nothing is read or started in it.
  expect(api.call.mock.calls.some(([method]) => method === "agent.startOptions")).toBe(false);
  fireEvent.change(within(composer).getByRole("textbox", { name: /Describe a task/ }), { target: { value: "Start" } });
  fireEvent.click(within(composer).getByRole("button", { name: "Send prompt" }));
  expect(api.call.mock.calls.some(([method]) => method === "session.create")).toBe(false);
  // Another project, whose folder is there, is as before.
  fireEvent.click(within(placeRow(composer)).getByRole("button", { expanded: false, name: /alpha/ }));
  fireEvent.click(screen.getByRole("option", { name: /beta/ }));
  await waitFor(() => expect(within(composer).queryByText(/not there any more/)).toBeNull());
});

/** A conversation that chose no project runs in a folder Synchord makes for it. */
it("starts with no project, naming no folder", async () => {
  render(<App />);
  await connected();
  const composer = screen.getByRole("region", { name: /New session/ });
  fireEvent.click(within(placeRow(composer)).getByRole("button", { expanded: false, name: /alpha/ }));
  fireEvent.click(screen.getByRole("option", { name: /No project/ }));
  expect(within(placeRow(composer)).getByRole("button", { expanded: false, name: /No project/ })).toBeTruthy();
  fireEvent.change(within(composer).getByRole("textbox", { name: /Describe a task/ }), { target: { value: "Plan a trip" } });
  fireEvent.click(within(composer).getByRole("button", { name: "Send prompt" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.create", expect.objectContaining({ agent: "codex", projectless: true })));
  expect(api.call.mock.calls.find(([method]) => method === "session.create")![1]).not.toHaveProperty("workspacePath");
});

it("lists one with no project under no project, says where it runs, and what deleting it takes", async () => {
  const owned = "/home/u/.local/state/synchord/projectless/p1";
  state = { ...state, sections: [], sessions: [{ ...saved("p1", owned), workspaceRoot: "own", projectless: true }, { ...saved("p2", "/projects/alpha"), projectId: "a" }] };
  render(<App />);
  await connected();
  const create = await screen.findByRole("button", { name: /New conversation in No project/ });
  // It is no project: the projects' count leaves it out.
  expect(document.querySelector(".session-count")?.textContent).toBe("2");
  // Its row says where it runs on hover, its folder's own name nowhere.
  const row = screen.getAllByRole("button", { name: /Conversation p1/ }).find((node) => node.classList.contains("session-open"))!;
  expect(row.getAttribute("title")).toContain(`runs in a folder of its own: ${owned}`);
  expect(screen.queryByText("p1", { exact: true })).toBeNull();
  fireEvent.click(create);
  const composer = screen.getByRole("region", { name: /New session/ });
  expect(within(placeRow(composer)).getByRole("button", { expanded: false, name: /No project/ })).toBeTruthy();

  fireEvent.click(screen.getByRole("button", { name: "Session actions for Conversation p1" }));
  fireEvent.click(screen.getByRole("button", { name: "Delete permanently" }));
  const dialog = screen.getByRole("dialog");
  expect(within(dialog).getByText(`It chose no project: the folder Synchord made for it, and the files in it, are deleted with it (${owned}).`)).toBeTruthy();
});

/**
 * A project with conversations could not be removed at all. It can now, after one confirmation that says how many
 * conversations go with it, archived ones included; the folder is not touched.
 */
it("removes a project with its conversations, archived ones included, after asking", async () => {
  state = { ...state, sessions: [saved("a", "/projects/alpha"), { ...saved("old", "/projects/alpha"), archived: true }, saved("b", "/projects/beta")] };
  render(<App />);
  await connected();
  const remove = () => fireEvent.click(screen.getByRole("button", { name: "Take alpha off the list; the folder stays" }));
  await screen.findByRole("button", { name: "Take alpha off the list; the folder stays" });
  remove();
  const dialog = screen.getByRole("dialog", { name: "Remove alpha from Synchord?" });
  expect(within(dialog).getByText("Its 2 conversations are deleted from Synchord, archived ones included.")).toBeTruthy();
  expect(within(dialog).getByText(/the folder and its files stay as they are/)).toBeTruthy();
  fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
  expect(api.call.mock.calls.some(([method]) => method === "session.delete" || method === "project.remove")).toBe(false);

  remove();
  await act(async () => { fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Remove project" })); });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("project.remove", { workspacePath: "/projects/alpha" }));
  expect(api.call).toHaveBeenCalledWith("session.delete", { sessionId: "a" });
  expect(api.call).toHaveBeenCalledWith("session.delete", { sessionId: "old" });
  expect(api.call).not.toHaveBeenCalledWith("session.delete", { sessionId: "b" });
  await waitFor(() => expect(screen.queryByRole("button", { name: /New conversation in alpha/ })).toBeNull());
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(screen.getByRole("button", { name: /New conversation in beta/ })).toBeTruthy();
});

/**
 * A saved conversation is deleted though its Agent's own copy could not be
 * cleared (Antigravity's server not answering):
 * the deletion went, what it left is said once however many deletions said
 * it, and never as an error.
 */
it("says what deleting conversations left behind, once, and still removes the project", async () => {
  const warning = "Synchord's saved conversation was deleted; Antigravity server history cleanup could not be confirmed: Antigravity's desktop server component is not installed";
  deleteWarnings = [warning];
  state = { ...state, sessions: [saved("a", "/projects/alpha"), saved("a2", "/projects/alpha")] };
  render(<App />);
  await connected();
  fireEvent.click(await screen.findByRole("button", { name: "Take alpha off the list; the folder stays" }));
  await act(async () => { fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Remove project" })); });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("project.remove", { workspacePath: "/projects/alpha" }));
  await waitFor(() => expect(document.querySelector(".notice-toast")?.textContent).toContain("Deleted, but not everything could be cleared"));
  // Both deletions said it; it is said once.
  expect(document.querySelectorAll(".notice-toast > span > span")).toHaveLength(1);
  expect(document.querySelector(".error-toast")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Dismiss" }));
  expect(document.querySelector(".notice-toast")).toBeNull();
});

it("keeps the project when one of its conversations cannot be deleted", async () => {
  state = { ...state, sessions: [saved("a", "/projects/alpha"), saved("a2", "/projects/alpha")] };
  refuseDelete = "a2";
  render(<App />);
  await connected();
  fireEvent.click(await screen.findByRole("button", { name: "Take alpha off the list; the folder stays" }));
  await act(async () => { fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Remove project" })); });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.delete", { sessionId: "a2" }));
  expect(api.call).not.toHaveBeenCalledWith("project.remove", expect.anything());
  expect(screen.getByRole("button", { name: /New conversation in alpha/ })).toBeTruthy();
});

// A named project with several folders, as Codex's
// desktop app has. The name heads the project wherever its folder's did, and
// a conversation started in it is told which other folders go with it.
it("names a project and gives it another folder from the sidebar", async () => {
  // A WSL project's folders are browsed in the dialog, from where the project is.
  const answer = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => method !== "folder.list" ? answer(method, params)
    : params.path === "/projects"
      ? { path: "/projects", parent: "/", folders: ["alpha", "beta", "docs"].map((name) => ({ name, path: `/projects/${name}`, hidden: false })), truncated: false }
      : { path: params.path, parent: "/projects", folders: [], truncated: false });
  render(<App />);
  await connected();
  fireEvent.click(await screen.findByRole("button", { name: "Name and folders of alpha" }));
  const dialog = await screen.findByRole("dialog", { name: "Project" });
  fireEvent.change(within(dialog).getByRole("textbox", { name: "Name" }), { target: { value: "Synchord" } });
  fireEvent.click(within(dialog).getByRole("button", { name: "Add folder…" }));
  fireEvent.click(await within(dialog).findByRole("button", { name: "docs" }));
  await within(dialog).findByText("No folders here.");
  fireEvent.click(within(dialog).getByRole("button", { name: "Use this folder" }));
  await within(dialog).findByText("/projects/docs");
  expect(api.pick).not.toHaveBeenCalled();
  fireEvent.click(within(dialog).getByRole("button", { name: "Save" }));

  await waitFor(() => expect(api.call).toHaveBeenCalledWith("project.update", { workspaceRoot: "a", name: "Synchord", folders: ["/projects/alpha", "/projects/docs"] }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  // The sidebar: its name, and that it has one more folder.
  const heading = await screen.findByRole("button", { name: /^Synchord/, expanded: true });
  expect(within(heading).getByLabelText("and 1 more folder").textContent).toBe("+1");
  expect(heading.getAttribute("title")).toBe("/projects/alpha\n/projects/docs");
  expect(screen.getByRole("button", { name: "New conversation in Synchord" })).toBeTruthy();
  // The other project is still called by its folder.
  expect(screen.getByRole("button", { name: "Name and folders of beta" })).toBeTruthy();

  // A new conversation in it: the name, and what goes with it.
  fireEvent.click(screen.getByRole("button", { name: "New conversation in Synchord" }));
  const composer = screen.getByRole("region", { name: /New session/ });
  // The chip above the composer says the other folders that go with it.
  const chosen = within(placeRow(composer)).getByRole("button", { expanded: false, name: /Synchord/ });
  expect(chosen.textContent).toContain("Also: docs");
});

/**
 * The Agent, the folder and its branch above the composer: the row under it is a conversation's, and a new
 * worktree, from the branch chosen in its chip, is made as the conversation
 * starts.
 */
it("starts in a new worktree from the branch chosen in its chip above the composer", async () => {
  const answer = api.call.getMockImplementation()!;
  const listing = { repositoryPath: "/projects/alpha", repositoryRevision: "r1", workspaceHead: "1abc", workspaceBranch: "main", repositoryDirty: false,
    stagedPaths: [], unstagedPaths: [], untrackedPaths: [], worktreeincludeRules: [], worktreeincludePaths: [], worktrees: [],
    branches: [{ name: "feature", head: "2", current: false }, { name: "main", head: "1", current: true, checkedOutAt: "/projects/alpha" }] };
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    if (method === "git.worktree.list") return listing;
    if (method === "git.worktree.create") return { source: "ref", carriedPaths: [], carriedStagedPaths: [], carriedUnstagedPaths: [], carriedUntrackedPaths: [], carriedIgnoredPaths: [],
      worktree: { id: "w1", repositoryPath: "/projects/alpha", workspacePath: "/state/worktrees/w1", branch: String(params.branch), head: "2", revision: "r", dirty: false, locked: false, prunable: false,
        sourceDirtyAtCreation: false, source: "ref", carriedPaths: [], sessionIds: [] } };
    return answer(method, params);
  });
  render(<App />);
  await connected();
  const composer = screen.getByRole("region", { name: /New session/ });
  // Under the box only what a conversation has there: no Agent, no folder.
  const controls = composer.querySelector<HTMLElement>(".new-conversation-controls")!;
  expect(within(controls).queryByRole("button", { name: /alpha|Codex/ })).toBeNull();
  const row = placeRow(composer);
  expect(within(row).getByRole("button", { name: /Codex/ })).toBeTruthy();
  expect(within(row).getByRole("button", { expanded: false, name: /alpha/ })).toBeTruthy();
  const branch = await within(row).findByRole("button", { name: "Branch: main" });
  fireEvent.click(branch);
  fireEvent.click(within(row).getByRole("switch", { name: "Worktree" }));
  expect(branch.getAttribute("aria-label")).toBe("Branch: main · new worktree");
  fireEvent.click(within(within(row).getByRole("dialog", { name: "Branch" })).getByRole("button", { name: /^feature/ }));
  expect(branch.getAttribute("aria-label")).toBe("Branch: feature · new worktree");
  fireEvent.click(screen.getByRole("button", { name: "Open without a message" }));
  // Listed under its project, not under the worktree's own folder.
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.create", expect.objectContaining({ workspacePath: "/state/worktrees/w1", projectId: "a" })));
  expect(api.call).toHaveBeenCalledWith("git.worktree.create", { workspacePath: "/projects/alpha", expectedRepositoryRevision: "r1",
    branch: expect.stringMatching(/^synchord\/\d{4}-\d{4}$/), source: "ref", startPoint: "feature" });
  // Kept for the project: its next conversation starts in a new one too.
  expect(JSON.parse(localStorage.getItem("synchord.start.worktree.v1")!)).toEqual({ "/projects/alpha": true });
});
