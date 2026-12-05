// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import { openStartMenu } from "./startMenu.test.helpers";
import { CLAUDE_BUILTIN_TOOLS } from "./ToolLimitsDialog";
import type { AgentEnvironmentChoice, AgentEnvironmentSetting } from "./desktopHostContract";
import { DEFAULT_DESKTOP_SETTINGS } from "./desktopSettings";
import type { WslHostStatus } from "./wslHost";

/**
 * Where a Windows desktop runs the Agents: a desktop that ran before goes on in WSL, a
 * new one with both is asked, one without WSL runs them on Windows, and
 * Settings, Environment switches sides. With both running the corner says nothing while they answer, no side is
 * the default, and the Agents' pages show one side at a time.
 */
const api = vi.hoisted(() => ({
  call: vi.fn(), connect: vi.fn(), disconnect: vi.fn(), probe: vi.fn(), environment: vi.fn(), setEnvironment: vi.fn(), services: vi.fn(), connectService: vi.fn(),
}));
vi.mock("./rpc", async (original) => ({
  ...await original<typeof import("./rpc")>(),
  agentEnvironment: api.environment,
  agentdServices: api.services,
  connectAgentdService: api.connectService,
  callAgentd: api.call,
  connectAgentd: api.connect,
  disconnectAgentd: api.disconnect,
  listenAgentd: vi.fn().mockResolvedValue(() => undefined),
  listenCompanionOpenSession: vi.fn().mockResolvedValue(() => undefined),
  listenCompanionRequests: vi.fn().mockResolvedValue(() => undefined),
  probeWslHost: api.probe,
  setAgentEnvironment: api.setEnvironment,
}));
vi.mock("./wslHost", async (original) => ({ ...await original<typeof import("./wslHost")>(), PREVIOUS_SERVICE_WAIT_MS: 1 }));

const wsl = (over: Partial<WslHostStatus> = {}): WslHostStatus => ({
  hostKind: "wsl", presence: "available", serviceSource: "bundled", selectedDistroFound: true,
  distros: [{ name: "Ubuntu", state: "stopped", version: 2, default: true }], defaultDistro: "Ubuntu", selectedDistro: "Ubuntu",
  agentd: { status: "unprobed" }, embedded: { available: true, version: "1.0.0", matchesInstalled: false }, ...over,
});
const windows: WslHostStatus = {
  hostKind: "windows", presence: "available", serviceSource: "bundled", selectedDistroFound: true, distros: [],
  agentd: { status: "found", version: "1.0.0", protocolVersion: 1 }, embedded: { available: true, version: "1.0.0", matchesInstalled: true },
};

let saved: AgentEnvironmentChoice | undefined;
const setting = (): AgentEnvironmentSetting => ({ available: true, windowsService: true, ...(saved ? { chosen: saved } : {}), wslDistro: "Ubuntu" });

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  saved = undefined;
  api.environment.mockImplementation(async () => setting());
  api.setEnvironment.mockImplementation(async (choice: AgentEnvironmentChoice) => { saved = choice; return setting(); });
  api.probe.mockImplementation(async () => saved === "windows" ? windows : wsl());
  api.connect.mockResolvedValue({ protocolVersion: 1 });
  api.disconnect.mockResolvedValue(undefined);
  api.services.mockResolvedValue({ dual: false, services: [] });
  api.call.mockImplementation(async (method: string) => {
    if (method === "agent.list") return { agents: [] };
    if (method === "state.snapshot") return { schemaVersion: 1, settings: { hiddenBuiltinAgents: [], builtinAgentOrder: ["codex", "claude", "antigravity", "grok", "muse"] }, projects: [], sessions: [] };
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "agent.health") return { agents: [] };
    throw new Error(`Unexpected test RPC: ${method}`);
  });
});
afterEach(cleanup);

it("asks a new desktop with WSL where its Agents run, and starts them on Windows when that is chosen", async () => {
  render(<App />);
  expect(await screen.findByRole("heading", { name: "Where should your Agents run?" })).toBeTruthy();
  expect(api.setEnvironment).toHaveBeenCalledWith("ask");
  expect(api.connect).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: /If you have not used WSL$/ }));
  await waitFor(() => expect(api.connect).toHaveBeenCalledTimes(1));
  expect(api.setEnvironment).toHaveBeenLastCalledWith("windows");
  await waitFor(() => expect(screen.queryByRole("heading", { name: "Where should your Agents run?" })).toBeNull());
  // Connected, the corner is the person alone.
  await waitFor(() => expect(document.querySelector(".service-notice")).toBeNull());
});

it("starts a new desktop without WSL on Windows, and never sends it to WSL's installer", async () => {
  api.probe.mockImplementation(async () => saved === "windows" ? windows : wsl({ presence: "notInstalled", distros: [], defaultDistro: undefined, selectedDistro: undefined, selectedDistroFound: false }));
  render(<App />);
  await waitFor(() => expect(api.connect).toHaveBeenCalledTimes(1));
  expect(api.setEnvironment).toHaveBeenLastCalledWith("windows");
  expect(screen.queryByRole("heading", { name: "Where should your Agents run?" })).toBeNull();
  expect(screen.queryByRole("button", { name: "Install WSL" })).toBeNull();
});

it("goes on in WSL on a desktop that ran before there was a choice", async () => {
  localStorage.setItem("synchord.desktop.settings.v11", JSON.stringify(DEFAULT_DESKTOP_SETTINGS));
  render(<App />);
  await waitFor(() => expect(api.connect).toHaveBeenCalledTimes(1));
  expect(api.setEnvironment).toHaveBeenCalledWith("wsl");
  expect(screen.queryByRole("heading", { name: "Where should your Agents run?" })).toBeNull();
});

async function openConnectionSettings() {
  fireEvent.click(screen.getByRole("button", { name: "Synchord menu" }));
  fireEvent.click(screen.getByRole("menuitem", { name: /^Settings/ }));
  fireEvent.click(await screen.findByRole("tab", { name: "Environment" }));
}

it("switches sides in Settings: the service stops, the choice is kept, and it starts on the other side", async () => {
  localStorage.setItem("synchord.desktop.settings.v11", JSON.stringify(DEFAULT_DESKTOP_SETTINGS));
  saved = "wsl";
  render(<App />);
  await waitFor(() => expect(api.connect).toHaveBeenCalledTimes(1));
  await openConnectionSettings();
  const group = await screen.findByRole("group", { name: "Agents run in" });
  expect(group.querySelector("[aria-pressed=true]")?.textContent).toBe("WSL");
  fireEvent.click(within(group).getByRole("button", { name: "Windows" }));
  // Said where the side is chosen, and done once the person goes on.
  expect(api.setEnvironment).not.toHaveBeenLastCalledWith("windows");
  fireEvent.click(within(screen.getByRole("group", { name: "Switch to Windows" })).getByRole("button", { name: "Switch" }));
  await waitFor(() => expect(api.connect).toHaveBeenCalledTimes(2));
  expect(api.disconnect).toHaveBeenCalled();
  expect(api.setEnvironment).toHaveBeenLastCalledWith("windows");
  expect(api.disconnect.mock.invocationCallOrder[0]).toBeLessThan(api.setEnvironment.mock.invocationCallOrder.at(-1)!);
});

// The service installs each Agent on Windows itself too (Claude
// Code from its manifest, Codex through npm, Muse Code's own): a missing one
// is offered Agent updates' Install, as in WSL, and its vendor's PowerShell
// way is said there when the service's route is refused.
it("offers a missing Agent on Windows its install from Agent updates, and PowerShell's way where the service refuses", async () => {
  localStorage.setItem("synchord.desktop.settings.v11", JSON.stringify(DEFAULT_DESKTOP_SETTINGS));
  saved = "windows";
  const codex = { id: "codex", name: "Codex", available: false, capabilities: [], models: [], reasoningEfforts: [], transports: [{ id: "native", name: "native", available: false, preferred: true, description: "" }] };
  api.call.mockImplementation(async (method: string, params?: { target?: string }) => {
    if (method === "agent.list") return { agents: [codex] };
    if (method === "state.snapshot") return { schemaVersion: 1, settings: { preferredAgent: "codex", hiddenBuiltinAgents: [], builtinAgentOrder: ["codex", "claude", "antigravity", "grok", "muse"] }, projects: [{ workspaceRoot: "a", workspacePath: "C:\\work\\alpha", lastOpenedAtUnixMs: 2 }], sessions: [] };
    if (method === "agent.update.status" && params?.target === "codex_cli") return { target: "codex_cli", phase: "failed", issue: "check_failed", installationAttempted: false };
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "agent.health") return { agents: [] };
    throw new Error(`Unexpected test RPC: ${method}`);
  });
  render(<App />);
  const page = await screen.findByRole("region", { name: /New session/ });
  expect(await within(page).findByText("Codex is not installed on this computer. Agent updates can install it, the vendor's official way.")).toBeTruthy();
  // The project's folder is named as Windows writes it.
  expect(within(page).getByRole("button", { name: /alpha/ })).toBeTruthy();
  fireEvent.click(within(page).getByRole("button", { name: "Install…" }));
  expect(await screen.findByText("Or install it yourself in PowerShell with npm install -g @openai/codex, then rescan the Agents.")).toBeTruthy();
});

// Both services at once, with no side the
// default: the corner names a side that does not
// answer and starts it again; Settings shows each side, nothing to choose.
let windowsState: "connected" | "failed" = "connected";
const both = () => ({ dual: true, services: [
  { side: "wsl", primary: true, state: "connected", serviceId: "wsl-1", environment: { kind: "wsl", distribution: "Ubuntu" } },
  { side: "windows", primary: false, state: windowsState, serviceId: "win-1", environment: { kind: "windows" } },
] });

it("says nothing in the corner while both answer, names a side that does not and starts it again, and makes neither the default", async () => {
  localStorage.setItem("synchord.desktop.settings.v11", JSON.stringify(DEFAULT_DESKTOP_SETTINGS));
  saved = "wsl";
  windowsState = "failed";
  api.services.mockImplementation(async () => both());
  api.connectService.mockImplementation(async () => { windowsState = "connected"; return both(); });
  render(<App />);
  await waitFor(() => expect(api.connect).toHaveBeenCalledTimes(1));
  await screen.findByRole("button", { name: "The Windows service is not connected" });
  expect(document.querySelector(".workbench-menu-attention")).not.toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Reconnect" }));
  await waitFor(() => expect(api.connectService).toHaveBeenCalledWith("windows"));
  await waitFor(() => expect(document.querySelector(".service-notice")).toBeNull());
  expect(document.querySelector(".workbench-menu-attention")).toBeNull();
  await openConnectionSettings();
  expect(screen.queryByRole("group", { name: "Agents run in" })).toBeNull();
  expect(within(screen.getByRole("region", { name: "Service on Windows" })).getByText("Connected")).toBeTruthy();
  expect(api.setEnvironment).not.toHaveBeenCalledWith("windows");
  expect(api.disconnect).not.toHaveBeenCalled();
});

// A side whose service is not connected stays on the
// start page, greyed, said so, with the way to connect it; without WSL there is
// no side to list (one service, no chip). A project on it is not swapped for
// the other side: the page says why it cannot start, and connects it.
it("greys a side whose service is not connected, connects it from the start page, and says so for a project on it", async () => {
  localStorage.setItem("synchord.desktop.settings.v11", JSON.stringify(DEFAULT_DESKTOP_SETTINGS));
  saved = "wsl";
  windowsState = "failed";
  api.services.mockImplementation(async () => both());
  api.connectService.mockImplementation(async () => { windowsState = "connected"; return both(); });
  const projects = [
    { workspaceRoot: "w1", workspacePath: "C:\\work\\app", lastOpenedAtUnixMs: 3, environment: { kind: "windows", serviceId: "win-1" } },
    { workspaceRoot: "l1", workspacePath: "/home/person/site", lastOpenedAtUnixMs: 2, environment: { kind: "wsl", serviceId: "wsl-1" } },
  ];
  const answer = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method: string, params: unknown) => method === "state.snapshot"
    ? { schemaVersion: 1, settings: { hiddenBuiltinAgents: [], builtinAgentOrder: ["codex", "claude", "antigravity", "grok", "muse"] }, projects, sessions: [] }
    : method === "folder.list" ? { path: "/", parent: null, folders: [], truncated: false } : answer(method, params));
  render(<App />);
  // The Windows project was the last opened: its side is said to be down, not swapped for WSL.
  const page = await screen.findByRole("region", { name: /New session/ });
  const chip = await within(page).findByRole("button", { name: "Where the conversation runs: This computer" });
  await within(page).findByText("This computer's service is not connected; once it is, a conversation can start here.");
  fireEvent.click(chip);
  const menu = screen.getByRole("menu", { name: "Where the conversation runs" });
  // Greyed, not a choice: its row connects it.
  expect(within(menu).queryByRole("menuitemradio", { name: /This computer/ })).toBeNull();
  expect(within(menu).getByRole("menuitemradio", { name: /WSL · Ubuntu/ })).toBeTruthy();
  const connect = within(menu).getByRole("menuitem", { name: "Connect This computer" });
  expect(connect.textContent).toContain("Disconnected");
  fireEvent.click(connect);
  await waitFor(() => expect(api.connectService).toHaveBeenCalledWith("windows"));
  // Connected, it is a side to choose again, the menu still open to show it come.
  await waitFor(() => expect(within(menu).getByRole("menuitemradio", { name: /This computer/ })).toBeTruthy());
  await waitFor(() => expect(within(page).queryByText(/service is not connected/)).toBeNull());
});

// The update and usage pages show one side at a time, act on
// it through its own service, and dot the other side when it is behind.
it("shows the Agents' pages one side at a time and acts on the side shown", async () => {
  localStorage.setItem("synchord.desktop.settings.v11", JSON.stringify(DEFAULT_DESKTOP_SETTINGS));
  saved = "wsl";
  windowsState = "connected";
  api.services.mockImplementation(async () => both());
  const claude = (version: string) => ({ id: "claude", name: "Claude Code", available: true, version, capabilities: [], models: [], reasoningEfforts: [] });
  api.call.mockImplementation(async (method: string, params: unknown, serviceId?: string) => {
    if (method === "agent.list") return { agents: [claude(serviceId === "win-1" ? "2.1.320 (Claude Code)" : "2.1.325 (Claude Code)")] };
    if (method === "state.snapshot") return { schemaVersion: 1, settings: { hiddenBuiltinAgents: [], builtinAgentOrder: ["claude", "codex", "antigravity", "grok", "muse"] }, projects: [], sessions: [] };
    if (method.endsWith(".status") || method.endsWith(".check")) return { phase: "idle", installationAttempted: false, ...(params && typeof params === "object" ? params : {}) };
    if (method === "agent.health") return { agents: [{ id: "claude", available: true, auth: serviceId === "win-1" ? "signed_out" : "signed_in", quotas: [], detail: "", actions: [] }] };
    throw new Error(`Unexpected test RPC: ${method}`);
  });
  render(<App />);
  await waitFor(() => expect(api.connect).toHaveBeenCalledTimes(1));
  fireEvent.click(screen.getByRole("button", { name: "Synchord menu" }));
  fireEvent.click(screen.getByRole("menuitem", { name: "Agent updates" }));
  const dialog = await screen.findByRole("dialog", { name: "Agent updates" });
  const sides = within(dialog).getByRole("group", { name: "Side" });
  expect(within(sides).getByRole("button", { name: "WSL · Ubuntu", pressed: true })).toBeTruthy();
  // Windows' Claude Code is behind WSL's: its tab says so before it is opened.
  await within(sides).findByRole("img", { name: "This computer needs a look" });
  fireEvent.click(within(sides).getByRole("button", { name: /^This computer/ }));
  await within(dialog).findByText("2.1.320 (Claude Code)");
  fireEvent.click(within(dialog).getByRole("button", { name: "Check for updates" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("agent.update.check", { target: "claude_cli" }, "win-1"));
  fireEvent.click(within(dialog).getByRole("button", { name: "Close" }));
  // The usage page opens on the side shown last, and reads that side's accounts.
  fireEvent.click(screen.getByRole("button", { name: "Synchord menu" }));
  fireEvent.click(screen.getByRole("menuitem", { name: "Usage and accounts" }));
  const usage = await screen.findByRole("dialog", { name: "Usage and accounts" });
  expect(within(within(usage).getByRole("group", { name: "Side" })).getByRole("button", { name: "This computer", pressed: true })).toBeTruthy();
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("agent.health", { agents: ["claude"] }, "win-1"));
});

// History with both sides: an Agent installed on Windows alone is
// Windows' store alone, read from Windows' service; WSL is not asked for it
// (WSL's Grok, not installed, said its
// reader could not start).
it("lists an Agent installed on one side alone by that side's store in History", async () => {
  localStorage.setItem("synchord.desktop.settings.v11", JSON.stringify(DEFAULT_DESKTOP_SETTINGS));
  saved = "wsl";
  windowsState = "connected";
  const history = { nativeHistoryAgents: ["grok"], nativeHistory: [{ agent: "grok", search: false, preview: true, resume: true }] };
  api.services.mockImplementation(async () => ({ ...both(), services: both().services.map((entry) => entry.side === "windows" ? { ...entry, ...history } : entry) }));
  api.connect.mockResolvedValue({ protocolVersion: 1, capabilities: history });
  const grok = (available: boolean) => ({ id: "grok", name: "Grok Build", available, capabilities: [], models: [], reasoningEfforts: [] });
  api.call.mockImplementation(async (method: string, _params: unknown, serviceId?: string) => {
    if (method === "agent.list") return { agents: [grok(serviceId === "win-1")] };
    if (method === "state.snapshot") return { schemaVersion: 1, settings: { hiddenBuiltinAgents: [], builtinAgentOrder: ["grok", "codex", "claude", "antigravity", "muse"] }, projects: [], sessions: [] };
    if (method === "nativeHistory.list") return { sessions: [] };
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "agent.health") return { agents: [] };
    throw new Error(`Unexpected test RPC: ${method}`);
  });
  render(<App />);
  await waitFor(() => expect(api.connect).toHaveBeenCalledTimes(1));
  fireEvent.click(screen.getByRole("button", { name: "Synchord menu" }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "History" }));
  fireEvent.click(await screen.findByRole("button", { name: /^Grok Build/ }));
  const stores = await screen.findByRole("group", { name: "Grok Build" });
  await within(stores).findByRole("button", { name: /^This computer/ });
  expect(within(stores).queryByRole("button", { name: /^WSL/ })).toBeNull();
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("nativeHistory.list", { agent: "grok" }, "win-1"));
  expect(api.call.mock.calls.some(([method, , serviceId]) => method === "nativeHistory.list" && serviceId === undefined)).toBe(false);
});


// Windows and WSL each have their own Claude Code, perhaps of another
// version: the start page's "Limit…" dialog lists the tools of the one on the
// side the conversation starts on, Synchord's own list until that side's is
// read, never the side in front's.
it("lists Claude Code's tools from the side the conversation starts on, and Synchord's own until that side's are read", async () => {
  localStorage.setItem("synchord.desktop.settings.v11", JSON.stringify(DEFAULT_DESKTOP_SETTINGS));
  saved = "wsl";
  windowsState = "connected";
  api.services.mockImplementation(async () => both());
  const projects = [
    { workspaceRoot: "l1", workspacePath: "/home/person/site", lastOpenedAtUnixMs: 3, environment: { kind: "wsl", serviceId: "wsl-1" } },
    { workspaceRoot: "w1", workspacePath: "C:\\work\\app", lastOpenedAtUnixMs: 2, environment: { kind: "windows", serviceId: "win-1" } },
  ];
  const claude = (tools: string[]) => ({ id: "claude", name: "Claude Code", available: true, capabilities: ["launch_permission_mode"], models: [], reasoningEfforts: [],
    permissionModes: [{ value: "bypassPermissions", name: "Bypass permissions" }, { value: "default", name: "Default" }],
    transports: [{ id: "native", name: "native", available: true, preferred: true, description: "" }],
    builtinTools: { version: "test", tools } });
  let windowsListed: (value: unknown) => void = () => undefined;
  const windowsList = new Promise((resolve) => { windowsListed = resolve; });
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>, serviceId?: string) => {
    if (method === "agent.list") return serviceId === "win-1" ? windowsList : { agents: [claude(["Read", "Edit", "Write", "Bash"])] };
    if (method === "state.snapshot") return { schemaVersion: 1, settings: { preferredAgent: "claude", hiddenBuiltinAgents: [], builtinAgentOrder: ["claude", "codex", "antigravity", "grok", "muse"] }, projects, sessions: [] };
    if (method === "agent.startOptions") return { options: [] };
    if (method === "folder.list") return { path: "/", parent: null, folders: [], truncated: false };
    if (method === "git.status") return { repository: false, revision: "fixture", changes: [] };
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "agent.health") return { agents: [] };
    if (method === "review.list") return { reviews: [] };
    if (method === "run.list") return { runs: [] };
    if (method === "schedule.list") return { tasks: [], activeRuns: [] };
    if (method === "settings.update") return params;
    return {};
  });
  render(<App />);
  const page = await screen.findByRole("region", { name: /New session/ });
  await within(page).findByRole("button", { name: "Open without a message" });
  const toolNames = async () => {
    fireEvent.click(within(await openStartMenu("tool_limits", "Tools")).getByRole("option", { name: "Limit…" }));
    const dialog = within(screen.getByRole("dialog", { name: "Tools Claude Code can use" }));
    const names = dialog.getAllByRole("checkbox").map((box) => box.closest("label")?.querySelector("strong")?.textContent);
    const unmeasured = Boolean(dialog.queryByText(/did not say which tools/));
    fireEvent.click(dialog.getByRole("button", { name: "Cancel" }));
    return { names, unmeasured };
  };
  const chooseSide = async (name: RegExp) => {
    fireEvent.click(within(page).getByRole("button", { name: /^Where the conversation runs:/ }));
    fireEvent.click(within(screen.getByRole("menu", { name: "Where the conversation runs" })).getByRole("menuitemradio", { name }));
    await waitFor(() => expect(screen.queryByRole("menu", { name: "Where the conversation runs" })).toBeNull());
  };
  await within(page).findByRole("button", { name: "Where the conversation runs: WSL · Ubuntu" });
  expect(await toolNames()).toEqual({ names: ["Read", "Edit", "Write", "Bash"], unmeasured: false });

  // Windows' list not read yet: Synchord's own, said to be that, not WSL's.
  await chooseSide(/This computer/);
  expect(await toolNames()).toEqual({ names: [...CLAUDE_BUILTIN_TOOLS], unmeasured: true });
  await act(async () => { windowsListed({ agents: [claude(["Read", "Edit", "Write", "Glob"])] }); });
  expect(await toolNames()).toEqual({ names: ["Read", "Edit", "Write", "Glob"], unmeasured: false });

  // Back on WSL, its own again.
  await chooseSide(/WSL · Ubuntu/);
  expect((await toolNames()).names).toEqual(["Read", "Edit", "Write", "Bash"]);
});

// A conversation already open says its limited tools against the Claude Code
// of the side it runs on, as the start page does for the side it starts on:
// a Windows conversation with WSL in front counts Windows' tools, Synchord's
// own until Windows' are read, never WSL's.
it("says an open conversation's limited tools against the Claude Code of the side it runs on", async () => {
  localStorage.setItem("synchord.desktop.settings.v11", JSON.stringify(DEFAULT_DESKTOP_SETTINGS));
  saved = "wsl";
  windowsState = "connected";
  Element.prototype.scrollIntoView = () => undefined;
  api.services.mockImplementation(async () => both());
  const projects = [
    { workspaceRoot: "l1", workspacePath: "/home/person/site", lastOpenedAtUnixMs: 3, environment: { kind: "wsl", serviceId: "wsl-1" } },
    { workspaceRoot: "w1", workspacePath: "C:\\work\\app", lastOpenedAtUnixMs: 2, environment: { kind: "windows", serviceId: "win-1" } },
  ];
  const conversation = (sessionId: string, workspaceRoot: string, workspacePath: string) => ({ sessionId, workspaceRoot, workspacePath, agent: "claude", agentVersion: "test",
    transport: "native", title: `Conversation ${sessionId}`, favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 2 });
  const sessions = [conversation("l", "l1", "/home/person/site"), conversation("w", "w1", "C:\\work\\app")];
  const claude = (tools: string[]) => ({ id: "claude", name: "Claude Code", available: true, capabilities: [], models: [], reasoningEfforts: [],
    transports: [{ id: "native", name: "native", available: true, preferred: true, description: "" }],
    builtinTools: { version: "test", tools } });
  let windowsListed: (value: unknown) => void = () => undefined;
  const windowsList = new Promise((resolve) => { windowsListed = resolve; });
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>, serviceId?: string) => {
    if (method === "agent.list") return serviceId === "win-1" ? windowsList : { agents: [claude(["Read", "Edit", "Write", "Bash"])] };
    if (method === "state.snapshot") return { schemaVersion: 1, settings: { preferredAgent: "claude", hiddenBuiltinAgents: [], builtinAgentOrder: ["claude", "codex", "antigravity", "grok", "muse"] }, projects, sessions };
    if (method === "session.open") {
      const opened = sessions.find((each) => each.sessionId === params.sessionId)!;
      return { agent: { id: "claude", name: "Claude Code", version: "test", protocolVersion: 1 }, openedExisting: true, nativeResumed: true, interruptedTurn: false, pendingApprovalsDropped: false,
        snapshot: { sessionId: opened.sessionId, workspaceRoot: opened.workspaceRoot, workspacePath: opened.workspacePath, transport: "native", runtime: "ready", seq: 0, configOptions: [], commands: [], turns: [] } };
    }
    if (method === "session.launchOptions") return { toolRestrictions: { allowTools: ["Read", "Edit", "Write"] } };
    if (method === "session.events") return { events: [], hasMore: false, snapshotSeq: 0, compactedPrefixOmitted: false };
    if (method === "session.skills") return { sessionId: params.sessionId, entries: [], supportsSteering: false };
    if (method === "session.feedback.list") return { revision: 1, drafts: [] };
    if (method === "nativeHistory.list") return { sessions: [] };
    if (method === "agent.startOptions") return { options: [] };
    if (method === "folder.list") return { path: "/", parent: null, folders: [], truncated: false };
    if (method === "git.status") return { repository: false, revision: "fixture", changes: [] };
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "agent.health") return { agents: [] };
    if (method === "review.list") return { reviews: [] };
    if (method === "run.list") return { runs: [] };
    if (method === "schedule.list") return { tasks: [], activeRuns: [] };
    if (method === "settings.update" || method === "session.focus" || method === "session.update") return params;
    return {};
  });
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  const mark = async () => {
    const found = await screen.findByRole("img", { name: "Limited when it started:" });
    return { count: found.textContent, words: found.getAttribute("title")?.split("\n").slice(1) };
  };

  // On Windows, its list not read yet: Synchord's own, not WSL's.
  fireEvent.click(screen.getByRole("button", { name: /Conversation w.*Claude Code/ }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.launchOptions", { sessionId: "w" }));
  const withheld = CLAUDE_BUILTIN_TOOLS.filter((tool) => !["Read", "Edit", "Write"].includes(tool));
  await waitFor(async () => expect((await mark()).count).toBe(`${withheld.length} tools limited`));
  // Windows' own once read: Glob and Grep, where WSL's has Bash.
  await act(async () => { windowsListed({ agents: [claude(["Read", "Edit", "Write", "Glob", "Grep"])] }); });
  await waitFor(async () => expect(await mark()).toEqual({ count: "2 tools limited", words: ["Without Glob, Grep"] }));

  // A conversation on WSL, the side in front, says WSL's.
  fireEvent.click(screen.getByRole("button", { name: /Conversation l.*Claude Code/ }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.launchOptions", { sessionId: "l" }));
  await waitFor(async () => expect(await mark()).toEqual({ count: "1 tool limited", words: ["Without Bash"] }));
});
